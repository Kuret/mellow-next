//! The browser supervisor knows the helper. Walk only that helper's children.
//! Read status relative to open proc directories so PID reuse cannot redirect
//! a lookup. We never need a command line, an environment or a memory map.
use super::{Engine, RendererStatus};
use rustix::fs::{Mode, OFlags, openat};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
};

struct Task {
    dir: File,
    pid: u32,
    text: String,
}

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|line| line.strip_prefix(key).map(str::trim))
}

fn read(directory: &File, name: &str) -> Option<String> {
    let source = openat(
        directory,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .ok()?;
    let mut value = String::new();
    File::from(source)
        .take(65537)
        .read_to_string(&mut value)
        .ok()?;
    (value.len() <= 65536).then_some(value)
}

impl Task {
    fn open(pid: u32, parent: u32) -> Option<Self> {
        if pid <= 1 || pid == std::process::id() {
            return None;
        }
        let dir = File::open(format!("/proc/{pid}")).ok()?;
        let text = read(&dir, "status")?;
        if field(&text, "Pid:")?.parse::<u32>().ok()? != pid
            || field(&text, "PPid:")?.parse::<u32>().ok()? != parent
        {
            return None;
        }
        Some(Self { dir, pid, text })
    }

    fn children(&self) -> Option<BTreeSet<u32>> {
        let mut children = BTreeSet::new();
        // Forking is not confined to the browser's main thread.
        for (index, entry) in fs::read_dir(format!("/proc/{}/task", self.pid))
            .ok()?
            .enumerate()
        {
            if index >= 1024 {
                return None;
            }
            let tid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let Some(list) = read(&self.dir, &format!("task/{tid}/children")) else {
                // A short-lived worker may already be gone.
                continue;
            };
            for id in list.split_ascii_whitespace() {
                children.insert(id.parse().ok()?);
                if children.len() > 256 {
                    return None;
                }
            }
        }
        Some(children)
    }
}

fn matches_task(text: &str, engine: Engine, target: Option<u32>) -> bool {
    if engine == Engine::WebKit {
        // WebKitGTK supplies no PID for a WebView. The test owns one view
        // in a new helper. Include every web process from that helper.
        return matches!(
            field(text, "Name:"),
            Some("WebKitWebProces" | "WebKitWebProcess")
        );
    }
    let Some(pid) = target else {
        return false;
    };
    if engine == Engine::Gecko {
        return field(text, "Pid:").and_then(|v| v.parse().ok()) == Some(pid);
    }
    // Chromium's renderer reports getpid() in its own PID namespace.
    field(text, "NSpid:").and_then(|v| v.split_ascii_whitespace().next_back()?.parse().ok())
        == Some(pid)
}

struct Walk {
    engine: Engine,
    target: Option<u32>,
    left: usize,
    found: Vec<String>,
}

impl Walk {
    fn visit(&mut self, parent: &Task, depth: usize) -> Option<()> {
        if depth > 8 {
            return None;
        }
        for pid in parent.children()? {
            self.left = self.left.checked_sub(1)?;
            let Some(child) = Task::open(pid, parent.pid) else {
                continue;
            };
            let before = self.found.len();
            self.visit(&child, depth + 1)?;
            // A namespace init can have the same local PID as the renderer
            // under its zygote. Count the innermost matching tasks. Separate
            // renderer namespaces may reuse PID 1, so report all candidates.
            if matches_task(&child.text, self.engine, self.target) && before == self.found.len() {
                self.found.push(child.text);
            }
        }
        Some(())
    }
}

fn filters(text: &str) -> Option<u32> {
    field(text, "Seccomp_filters:")?.parse().ok()
}

fn summarize<'a>(
    baseline: &str,
    tasks: impl IntoIterator<Item = &'a str>,
) -> Option<RendererStatus> {
    let base = filters(baseline);
    let mut added_filter = base.map(|_| true);
    let mut no_new_privs = true;
    let mut empty_caps = true;
    let mut seccomp = true;
    let mut count = 0u16;
    for text in tasks {
        no_new_privs &= field(text, "NoNewPrivs:")? == "1";
        let caps = field(text, "CapEff:")?;
        empty_caps &= !caps.is_empty() && caps.bytes().all(|b| b == b'0');
        seccomp &= field(text, "Seccomp:")? == "2";
        added_filter = added_filter.and_then(|ok| Some(ok && filters(text)? > base?));
        count = count.checked_add(1)?;
    }
    (count != 0).then_some(RendererStatus::Linux {
        count,
        no_new_privs,
        empty_caps,
        seccomp,
        added_filter,
    })
}

pub(super) fn observe(helper: u32, engine: Engine, target: Option<u32>) -> Option<RendererStatus> {
    let root = Task::open(helper, std::process::id())?;
    let mut tree = Walk {
        engine,
        target,
        left: 256,
        found: Vec::new(),
    };
    tree.visit(&root, 0)?;
    let parent = fs::read_to_string("/proc/self/status").ok()?;
    summarize(&parent, tree.found.iter().map(String::as_str))
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = "Pid:\t67\nNSpid:\t67 4 1\nNoNewPrivs:\t1\nCapEff:\t0000000000000000\nSeccomp:\t2\nSeccomp_filters:\t3\n";

    #[test]
    fn only_a_matching_namespace_is_counted() {
        assert!(matches_task(SAMPLE, Engine::Chromium, Some(1)));
        assert!(!matches_task(SAMPLE, Engine::Chromium, Some(4)));
        assert!(!matches_task(SAMPLE, Engine::ChromiumUblock, Some(67)));
        assert!(matches_task(SAMPLE, Engine::Gecko, Some(67)));
        assert!(!matches_task(SAMPLE, Engine::Gecko, Some(1)));
        assert!(matches_task(
            "Name:\tWebKitWebProces\n",
            Engine::WebKit,
            None
        ));
        assert!(!matches_task(
            "Name:\tWebKitNetworkPr\n",
            Engine::WebKit,
            None
        ));
        assert!(!matches_task(
            "Name:\tWebKitWebProces\n",
            Engine::Chromium,
            None
        ));
    }

    #[test]
    fn one_weaker_sample_cannot_hide_behind_a_stronger_one() {
        let base = "Seccomp_filters:\t2";
        assert_eq!(
            summarize(base, [SAMPLE]),
            Some(RendererStatus::Linux {
                count: 1,
                no_new_privs: true,
                empty_caps: true,
                seccomp: true,
                added_filter: Some(true)
            })
        );
        let other = "NoNewPrivs: 0\nCapEff: 0020\nSeccomp: 0\nSeccomp_filters: 2";
        assert_eq!(
            summarize(base, [SAMPLE, other]),
            Some(RendererStatus::Linux {
                count: 2,
                no_new_privs: false,
                empty_caps: false,
                seccomp: false,
                added_filter: Some(false)
            })
        );
        assert!(matches!(
            summarize("", [SAMPLE]),
            Some(RendererStatus::Linux {
                added_filter: None,
                ..
            })
        ));
        assert!(summarize(base, [SAMPLE, "Seccomp: 2"]).is_none());
        assert!(summarize(base, []).is_none());
    }

    #[test]
    fn a_reported_pid_cannot_select_an_unrelated_process() {
        let mut helper = std::process::Command::new("sleep")
            .arg("3")
            .spawn()
            .unwrap();
        let other = std::process::id();
        let result = observe(helper.id(), Engine::Gecko, Some(other));
        let bad_parent = observe(other, Engine::Chromium, Some(helper.id()));
        let _ = helper.kill();
        helper.wait().unwrap();
        assert_eq!(result, None);
        assert_eq!(bad_parent, None);
    }
}

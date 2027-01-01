//! Drive a linked comparison without a window. Read one command per line
//! from a file as it grows, print the pane states and save raw frames.
//! Use it with a local fixture or a public page. It never signs in.
use anyhow::{Context, Result};
use gpui::{App, px, size};
use mellow_desktop::{
    layout::{Rect, rect},
    page::{Adapters, Profile, Storage, comparison::Comparison},
};
use mellow_host::{WebAction as Web, compare::Mode};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

fn state(scene: &Comparison) -> String {
    let panes = scene
        .panes
        .iter()
        .map(|p| {
            format!(
                "{}[{}{}{}]{}={}",
                p.engine,
                if p.loading { "L" } else { "-" },
                if p.ready() { "R" } else { "-" },
                if p.failed { "F" } else { "-" },
                scene
                    .panes
                    .iter()
                    .position(|q| std::ptr::eq(p, q))
                    .map(|i| format!("{:?}", scene.standing(i)))
                    .unwrap_or_default(),
                p.url
            )
        })
        .collect::<Vec<_>>()
        .join("  ");
    format!(
        "leader={} {:?} idle={} stopped={:?}  {panes}",
        scene.leader(),
        scene.mode(),
        scene.can_inspect(),
        scene.stopped()
    )
}

fn shot(scene: &Comparison, out: &std::path::Path, name: &str) -> Result<()> {
    for (i, pane) in scene.panes.iter().enumerate() {
        let Some(image) = &pane.image else { continue };
        let s = image.size(0);
        let bytes = image.as_bytes(0).context("frame")?;
        std::fs::write(
            out.join(format!("{name}-{i}.{}x{}.bgra", s.width.0, s.height.0)),
            bytes,
        )?;
    }
    Ok(())
}

struct Lab {
    scene: Comparison,
    storage: Storage,
    out: PathBuf,
    area: Rect,
    until: Instant,
    ready: bool,
}

impl Lab {
    fn run(&mut self, line: &str, cx: &mut App) -> Result<bool> {
        let args = line.split(' ').collect::<Vec<_>>();
        let scene = &mut self.scene;
        let lead = scene.leader();
        let at = |x: &str, y: &str| -> Result<_> {
            Ok(scene.panes[lead].bounds.origin
                + gpui::point(px(x.parse::<f32>()?), px(y.parse::<f32>()?)))
        };
        match args.as_slice() {
            ["wait", ms] => self.until = Instant::now() + Duration::from_millis(ms.parse()?),
            ["ready", ms] => {
                self.ready = true;
                self.until = Instant::now() + Duration::from_millis(ms.parse()?)
            }
            ["shot", name] => shot(scene, &self.out, name)?,
            ["move", x, y] => scene.motion(at(x, y)?),
            ["down", x, y] => {
                let pos = at(x, y)?;
                scene.motion(pos);
                scene.press(lead, pos);
            }
            ["up", x, y] => {
                let pos = at(x, y)?;
                scene.release(pos);
            }
            ["scroll", x, y, dy] => {
                let pos = at(x, y)?;
                scene.motion(pos);
                scene.scroll(lead, pos, 0, dy.parse()?, true);
            }
            ["type", ..] => {
                for c in line[5..].chars() {
                    for down in [true, false] {
                        scene.keyboard(Web::Key {
                            code: if c.is_ascii_alphanumeric() {
                                c.to_ascii_uppercase() as u16
                            } else {
                                32
                            },
                            modifiers: 0,
                            text: if down { c.to_string() } else { String::new() },
                            down,
                        });
                    }
                }
            }
            ["enter"] => {
                for down in [true, false] {
                    scene.keyboard(Web::Key {
                        code: 13,
                        modifiers: 0,
                        text: "\r".into(),
                        down,
                    });
                }
            }
            ["sample", x, y] => {
                let pos = at(x, y)?;
                scene.motion(pos);
                scene.toggle_sample();
                scene.press(lead, pos);
            }
            ["follow"] => scene.choose_mode(Mode::Follow),
            ["mirror"] => scene.choose_mode(Mode::Mirror),
            ["reload"] => scene.reload(false),
            ["back"] => {
                if let Some(step) = scene.history(false) {
                    scene.travel(step)
                }
            }
            ["lead", n] => scene.resume(n.parse()?),
            ["restart"] => scene.restart(
                self.area,
                1.,
                Some(Profile::new(&mut self.storage, None)),
                cx,
            ),
            ["quit"] => return Ok(false),
            _ => anyhow::bail!("unknown command"),
        }
        Ok(true)
    }
}

// One folder of site data per output folder, kept between two runs.
fn storage(out: &std::path::Path) -> Storage {
    let owner = mellow_model::Id::from_u128(1);
    let record = out.join("store");
    let store = match std::fs::read_to_string(&record) {
        Ok(id) => mellow_sites::Store::recorded(out, owner, id.parse().expect("id")),
        Err(_) => mellow_sites::Store::reserve(out, owner),
    }
    .expect("site data");
    std::fs::write(record, store.id().to_string()).expect("record");
    Storage::saved(store)
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let url = args.next().context("address")?;
    let script = PathBuf::from(args.next().context("command file")?);
    let out = PathBuf::from(args.next().context("output folder")?);
    let failure = Rc::new(RefCell::new(None));
    let result = failure.clone();
    gpui_platform::headless().run(move |cx: &mut App| {
        let wanted = std::env::var("LINKED_ENGINES").unwrap_or_default();
        let engines = Adapters::installed()
            .for_comparison(&url, false)
            .comparisons()
            .into_iter()
            .find(|set| {
                wanted.is_empty() || set.available().collect::<Vec<_>>().join(",") == wanted
            })
            .expect("engines");
        let count = engines.available().count() as f32;
        let area = rect(0., 0., 480. * count + 6. * (count - 1.), 746.);
        let mut storage = storage(&out);
        let scene = Comparison::new(
            url,
            engines,
            0,
            area,
            1.,
            Some(Profile::new(&mut storage, None)),
        )
        .expect("comparison");
        let mut lab = Lab {
            scene,
            storage,
            out,
            area,
            until: Instant::now(),
            ready: false,
        };
        cx.spawn(async move |cx| {
            let mut line = 0;
            let mut last = String::new();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(7))
                    .await;
                let next = cx.update(|cx| -> Result<bool> {
                    lab.scene.poll(cx);
                    if lab.scene.opening() {
                        lab.scene
                            .open_waiting(Some(Profile::new(&mut lab.storage, None)));
                    }
                    let now = state(&lab.scene);
                    if now != last {
                        println!("{now}");
                        last = now;
                    }
                    if lab.ready && lab.scene.can_link() {
                        lab.ready = false;
                        lab.until = Instant::now();
                    }
                    if Instant::now() < lab.until {
                        return Ok(true);
                    }
                    let text = std::fs::read_to_string(&script).unwrap_or_default();
                    let Some(command) = text
                        .split_inclusive('\n')
                        .nth(line)
                        .and_then(|s| s.strip_suffix('\n'))
                    else {
                        return Ok(true);
                    };
                    line += 1;
                    println!("> {command}");
                    lab.run(command, cx)
                });
                match next {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        println!("! {e:#}");
                    }
                }
            }
            cx.update(|cx| {
                lab.scene.close(cx);
                drop(lab.storage.retire());
                cx.quit();
            });
            drop(failure);
        })
        .detach();
        let _ = size::<gpui::Pixels>;
    });
    mellow_host::wait_for_renderers(Duration::from_secs(4));
    result.take().map_or(Ok(()), Err)
}

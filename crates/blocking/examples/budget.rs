//! cargo run -p mellow-blocking --release --example budget -- <resolved .txt directory> <corpus/pages> [gecko|chromium|webkit|ladybird|android|ios]
//! Run with TMPDIR on disk. A second process maps the same pages so Linux
//! counts only the helper's private memory in smaps_rollup. To replay exactly
//! this base with the Gecko runner, set MELLOW_BUDGET_SAVE to a new file.
use mellow_blocking::*;
use serde_json::Value;
use std::{
    env, fs,
    hint::black_box,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if args[0] == "--helper" {
        helper(&args[1], &args[2], &args[3]);
        return;
    }
    let flavor = args.get(2).map(String::as_str).unwrap_or("gecko");
    let target = Target {
        flavor: match flavor {
            "gecko" => Flavor::Gecko,
            "chromium" | "android" => Flavor::Chromium,
            "webkit" | "ios" => Flavor::WebKit,
            "ladybird" => Flavor::Ladybird,
            _ => panic!("unknown flavor"),
        },
        mobile: matches!(flavor, "android" | "ios"),
    };
    let names = [
        "ubo-ads",
        "ubo-badware",
        "ubo-privacy",
        "ubo-unbreak",
        "ubo-quick",
        "easylist",
        "easyprivacy",
        "urlhaus",
        "peter-lowe",
        "adguard-dutch",
    ];
    let texts = names
        .map(|name| fs::read_to_string(Path::new(&args[0]).join(format!("{name}.txt"))).unwrap());
    let sources: Vec<_> = names
        .iter()
        .zip(&texts)
        .map(|(id, text)| Source {
            id,
            text,
            trust: if id.starts_with("ubo-") {
                Trust::Trusted
            } else {
                Trust::Standard
            },
            stop: matches!(*id, "ubo-badware" | "urlhaus"),
        })
        .collect();
    let start = Instant::now();
    let compiled = compile(target, &sources).unwrap();
    println!(
        "{flavor} compile={:?} bytes={}",
        start.elapsed(),
        compiled.bytes.len()
    );
    for (name, s) in &compiled.lists {
        println!(
            "{name} network={} cosmetic={} scriptlets={} unsupported={}",
            s.network, s.cosmetic, s.scriptlets, s.unsupported
        );
        assert!(s.network + s.cosmetic + s.scriptlets > 0);
    }
    let start = Instant::now();
    if target.flavor == Flavor::WebKit {
        let chunks = webkit_lists(target, &sources, "").unwrap();
        println!(
            "webkit_export={:?} chunks={} json_bytes={}",
            start.elapsed(),
            chunks.len(),
            chunks.iter().map(|list| list.json.len()).sum::<usize>()
        );
        let mut blocks = 0;
        for chunk in &chunks {
            let entries: Vec<Value> = serde_json::from_str(&chunk.json).unwrap();
            assert!(entries.len() <= 40_000);
            let count = entries
                .iter()
                .filter(|e| e["action"]["type"] == "block")
                .count();
            blocks += count;
            println!("entries={} blocks={count}", entries.len());
        }
        println!("total_blocks={blocks}");
    }
    if target.flavor == Flavor::Ladybird {
        let text = ladybird_text(target, &sources);
        println!(
            "ladybird_export={:?} text_bytes={} lines={}",
            start.elapsed(),
            text.len(),
            text.lines().count()
        );
        // LibFetch builds and serializes a fresh FilterSet at each start.
        let mut times = Vec::new();
        for _ in 0..7 {
            let start = Instant::now();
            let mut filters = adblock::lists::FilterSet::new(false);
            filters.add_filter_list(text.clone(), Default::default());
            let engine = adblock::Engine::new_with_filter_set(filters);
            black_box(engine.serialize());
            times.push(start.elapsed());
        }
        println!(
            "ladybird_filter_compile_median={:?}",
            percentile(&mut times, 50)
        );
    }
    let path = env::temp_dir().join(format!("mellow-budget-{}.rules", std::process::id()));
    std::io::Write::write_all(&mut fs::File::create_new(&path).unwrap(), &compiled.bytes).unwrap();
    if let Some(output) = env::var_os("MELLOW_BUDGET_SAVE") {
        std::io::Write::write_all(&mut fs::File::create_new(output).unwrap(), &compiled.bytes)
            .unwrap();
    }
    let mapping = map(path.to_str().unwrap());
    assert_eq!(&mapping[..], &compiled.bytes);
    let status = Command::new(env::current_exe().unwrap())
        .arg("--helper")
        .arg(&path)
        .arg(serde_json::to_string(&compiled.sha256).unwrap())
        .arg(&args[1])
        .status()
        .unwrap();
    black_box(mapping);
    fs::remove_file(path).unwrap();
    assert!(status.success());
}

fn map(path: &str) -> memmap2::Mmap {
    // SAFETY: the parent creates this file exclusively and keeps it immutable until exit.
    unsafe { memmap2::Mmap::map(&fs::File::open(path).unwrap()).unwrap() }
}
fn private() -> i64 {
    fs::read_to_string("/proc/self/smaps_rollup")
        .unwrap_or_default()
        .lines()
        .filter(|s| s.starts_with("Private_Clean:") || s.starts_with("Private_Dirty:"))
        .map(|s| s.split_whitespace().nth(1).unwrap().parse::<i64>().unwrap())
        .sum()
}
fn percentile(times: &mut [Duration], p: usize) -> Duration {
    times.sort_unstable();
    times[(times.len() * p).div_ceil(100) - 1]
}
fn helper(path: &str, hash: &str, pages: &str) {
    let hash = serde_json::from_str(hash).unwrap();
    let mut entries: Vec<_> = fs::read_dir(pages)
        .unwrap()
        .map(|d| d.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    entries.sort();
    let pages: Vec<Value> = entries
        .iter()
        .map(|dir| serde_json::from_slice(&fs::read(dir.join("requests.json")).unwrap()).unwrap())
        .collect();
    let mut queries = vec![];
    let mut recorded = 0;
    for page in &pages {
        assert_eq!(page["format"], 1);
        assert!(page.as_object().unwrap().keys().all(|s| matches!(
            s.as_str(),
            "format" | "id" | "group" | "top" | "recorded" | "requests"
        )));
        let top = page["top"].as_str().unwrap();
        for (i, r) in page["requests"].as_array().unwrap().iter().enumerate() {
            assert!(
                r.as_object()
                    .unwrap()
                    .keys()
                    .all(|s| matches!(s.as_str(), "kind" | "url" | "method" | "source" | "via"))
            );
            if !page["recorded"].is_null() {
                recorded += 1;
            }
            let mut k = r["kind"].as_str().unwrap().to_owned();
            k[..1].make_ascii_uppercase();
            if k == "Websocket" {
                k = "WebSocket".into();
            }
            queries.push(Query {
                url: r["url"].as_str().unwrap(),
                kind: serde_json::from_value(k.into()).unwrap(),
                top,
                source: if i == 0 {
                    ""
                } else {
                    r["source"].as_str().unwrap_or(top)
                },
                method: r["method"].as_str().unwrap_or("GET"),
            });
        }
    }
    // Commit the measurement buffer before the baseline, so recording each
    // duration does not count against the policy's private pages.
    let mut times = vec![Duration::MAX; queries.len().max(10_000)];
    black_box(&times);
    let before = private();
    let mut opens = Vec::new();
    let mut overlays = Vec::new();
    let open = || {
        let base = Base::open(map(path), hash).unwrap();
        let library = Library::open(
            &fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../resources/ublock/library.json"
            ))
            .unwrap(),
        )
        .unwrap();
        let start = Instant::now();
        let policy = Policy::new(
            base,
            library,
            &Overlay {
                rules: "||bench.test^".into(),
                ..Overlay::default()
            },
        )
        .unwrap();
        let overlay = start.elapsed();
        assert!(policy.self_check());
        (policy, overlay)
    };
    let start = Instant::now();
    let (p, time) = open();
    opens.push(start.elapsed());
    overlays.push(time);
    let installed = private() - before;
    assert!(!queries.is_empty());
    let mut blocked = 0;
    for (slot, q) in times.iter_mut().zip(queries.iter().cycle()) {
        let start = Instant::now();
        let result = black_box(p.check(q));
        *slot = start.elapsed();
        if result != Verdict::Allow {
            blocked += 1;
        }
    }
    let mut frames = vec![];
    for q in queries
        .iter()
        .filter(|q| matches!(q.kind, Kind::Document | Kind::Frame))
        .cycle()
        .take(100)
    {
        let start = Instant::now();
        let doc = p.document(q.url, q.top);
        black_box(page_scripts(q.url, &doc));
        frames.push(start.elapsed());
    }
    let after = private() - before;
    drop(p);
    for _ in 1..20 {
        let start = Instant::now();
        let (p, time) = open();
        opens.push(start.elapsed());
        overlays.push(time);
        drop(p);
    }
    println!(
        "open_p95={:?} overlay_p95={:?} private_kib={installed}",
        percentile(&mut opens, 95),
        percentile(&mut overlays, 95),
    );
    println!(
        "requests={} recorded={recorded} checks={} blocked={blocked} median={:?} p99={:?} document_p95={:?} private_after_kib={}",
        queries.len(),
        times.len(),
        percentile(&mut times, 50),
        percentile(&mut times, 99),
        percentile(&mut frames, 95),
        after
    );
}

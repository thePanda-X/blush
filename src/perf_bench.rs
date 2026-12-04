//! Ad-hoc timing for the streaming render path. Run with:
//! `cargo test --release perf_bench -- --ignored --nocapture`
#![cfg(test)]

use std::time::Instant;

use crate::theme::Theme;

pub fn sample_reply(kb: usize) -> String {
    let para = "Here is a paragraph explaining what the change does, with some `inline code`, a **bold** bit, \
and a [link](https://example.com/docs/page). It wraps across several lines at normal terminal widths.\n\n";
    let list = "- first point about the design\n- second point, a little longer so that it wraps around\n- third\n\n";
    let code = "```rust\nfn handle(&mut self, ev: Event<'_>) -> Result<()> {\n    let x = self.items.iter().map(|i| i.len()).sum::<usize>();\n    if x > 10 {\n        println!(\"big: {x}\");\n    }\n    Ok(())\n}\n```\n\n";
    let mut s = String::new();
    let mut i = 0;
    while s.len() < kb * 1024 {
        match i % 4 {
            0 | 2 => s.push_str(para),
            1 => s.push_str(list),
            _ => s.push_str(code),
        }
        i += 1;
    }
    s
}

#[test]
#[ignore]
fn perf_bench() {
    let th = Theme::blush();
    crate::markdown::preload_now();
    for kb in [4usize, 16, 48] {
        let md = sample_reply(kb);
        // Simulate a stream: render growing prefixes, ~120 bytes per frame.
        let mut cp = None;
        let mut frames = 0u32;
        let t = Instant::now();
        let mut n = 0;
        let mut worst = 0f64;
        while n < md.len() {
            n = (n + 120).min(md.len());
            while !md.is_char_boundary(n) {
                n += 1;
            }
            let f = Instant::now();
            let lines = crate::markdown::render_streaming(&mut cp, &md[..n], 100, &th);
            let _ = crate::markdown::code_blocks(&md[..n]);
            let _ = crate::links::scan(&lines, Some(&md[..n]));
            worst = worst.max(f.elapsed().as_secs_f64() * 1e3);
            frames += 1;
        }
        let total = t.elapsed().as_secs_f64() * 1e3;
        let f = Instant::now();
        let _ = crate::markdown::render(&md, 100, &th);
        let full = f.elapsed().as_secs_f64() * 1e3;
        println!(
            "{kb:>3} KB: {frames} frames, total {total:.1} ms, avg {:.3} ms/frame, last-frame-ish worst {worst:.3} ms, one full render {full:.3} ms",
            total / frames as f64
        );
    }
}

#[test]
#[ignore]
fn perf_split() {
    let th = Theme::blush();
    crate::markdown::preload_now();
    let md = sample_reply(48);
    let no_code: String = md.split("```rust").map(|p| p.split_once("```\n").map(|x| x.1).unwrap_or(p)).collect();
    let t = Instant::now();
    let _ = crate::markdown::render(&no_code, 100, &th);
    println!("no code ({} KB): {:.2} ms", no_code.len() / 1024, t.elapsed().as_secs_f64() * 1e3);
    let code = "fn handle(&mut self, ev: Event<'_>) -> Result<()> {\n    let x = self.items.iter().map(|i| i.len()).sum::<usize>();\n    if x > 10 {\n        println!(\"big: {x}\");\n    }\n    Ok(())\n}";
    let t = Instant::now();
    for _ in 0..100 {
        let _ = crate::markdown::highlight(code, "rust", &th);
    }
    println!("highlight 7-line block: {:.3} ms each", t.elapsed().as_secs_f64() * 1e3 / 100.0);
    let t = Instant::now();
    for _ in 0..100 {
        let _ = crate::markdown::code_blocks(&md);
    }
    println!("code_blocks 48KB: {:.3} ms", t.elapsed().as_secs_f64() * 1e3 / 100.0);
}

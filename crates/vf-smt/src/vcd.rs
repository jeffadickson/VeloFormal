use crate::solver::TraceFrame;
use std::collections::HashMap;
use std::fmt::Write;
use vf_ir::Module;

fn sanitize_vcd_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_whitespace() { '_' } else { c })
        .collect()
}

/// Write a standard IEEE 1364 VCD waveform file from a formal counterexample or cover trace.
pub fn write_vcd(m: &Module, frames: &[TraceFrame]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "$version VeloFormal $end");
    let _ = writeln!(out, "$timescale 1ns $end");
    let _ = writeln!(out, "$scope module {} $end", sanitize_vcd_name(&m.name));

    let mut sig_meta: Vec<(String, u32, String, bool)> = Vec::new();
    for (i, s) in m.signals.iter().enumerate() {
        if s.name.starts_with('$') {
            continue;
        }
        let id = vcd_id(i);
        let safe_name = sanitize_vcd_name(&s.name);
        let _ = writeln!(out, "$var wire {} {} {} $end", s.width, id, safe_name);
        sig_meta.push((s.name.clone(), s.width, id, s.is_clock));
    }

    let _ = writeln!(out, "$upscope $end");
    let _ = writeln!(out, "$enddefinitions $end");

    // Determine whether each clock signal actually varies in the solver trace (e.g. clk2fflogic /
    // multi-clock / negedge). Only synthesize cosmetic 0->1 edges when the solver left a single
    // synchronous clock constant across all frames.
    let mut synth_clock: Vec<bool> = vec![false; sig_meta.len()];
    for (idx, (name, _, _, is_clk)) in sig_meta.iter().enumerate() {
        if !*is_clk {
            continue;
        }
        let mut first_val: Option<&str> = None;
        let mut varies = false;
        for frame in frames {
            if let Some((_, val)) = frame.values.iter().find(|(n, _)| n == name) {
                match first_val {
                    None => first_val = Some(&val.bits),
                    Some(prev) if prev != val.bits => {
                        varies = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        synth_clock[idx] = !varies;
    }

    let mut prev_vals: Vec<Option<String>> = vec![None; sig_meta.len()];

    for (fi, frame) in frames.iter().enumerate() {
        let t_lo = frame.step * 10;
        let t_hi = t_lo + 5;
        let frame_map: HashMap<&str, &str> = frame
            .values
            .iter()
            .map(|(n, v)| (n.as_str(), v.bits.as_str()))
            .collect();

        let _ = writeln!(out, "#{t_lo}");
        if fi == 0 {
            let _ = writeln!(out, "$dumpvars");
        }
        for (idx, (name, width, id, _is_clk)) in sig_meta.iter().enumerate() {
            if let Some(&bits) = frame_map.get(name.as_str()) {
                if synth_clock[idx] {
                    let _ = writeln!(out, "0{id}");
                    prev_vals[idx] = Some("0".to_string());
                } else {
                    if fi > 0 && prev_vals[idx].as_deref() == Some(bits) {
                        continue;
                    }
                    if *width == 1 {
                        let _ = writeln!(out, "{bits}{id}");
                    } else {
                        let _ = writeln!(out, "b{bits} {id}");
                    }
                    prev_vals[idx] = Some(bits.to_string());
                }
            }
        }
        if fi == 0 {
            let _ = writeln!(out, "$end");
        }

        // Toggle synthetic single-domain clocks mid-cycle so waveforms read naturally in GTKWave / Surfer.
        let mut any_clk = false;
        for (idx, (_, _, id, _)) in sig_meta.iter().enumerate() {
            if synth_clock[idx] {
                if !any_clk {
                    let _ = writeln!(out, "#{t_hi}");
                    any_clk = true;
                }
                let _ = writeln!(out, "1{id}");
                prev_vals[idx] = Some("1".to_string());
            }
        }
    }

    out
}

fn vcd_id(mut n: usize) -> String {
    // Printable ASCII 33..=126 (`!`..=`~`)
    let mut s = String::new();
    loop {
        s.push((33 + (n % 94)) as u8 as char);
        n /= 94;
        if n == 0 {
            break;
        }
        n -= 1;
    }
    s
}

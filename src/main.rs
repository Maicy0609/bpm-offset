//! bpm-offset: 输入音频文件, 自动识别 BPM 和第一拍延迟 (offset)。
//!
//! 只有一个依赖 symphonia (纯 Rust 解码 MP3/WAV/FLAC/OGG), 其余全部手写。
//! 算法: 谱通量 onset 包络 -> 自相关找周期 -> 节拍网格相位拟合。

use std::env;
use std::fs;
use std::path::Path;
use std::process::exit;

const SR: u32 = 22050;
const FRAME: usize = 512;
const HOP: usize = 64;

struct Report {
    duration_s: f64,
    bpm: f64,
    confidence: f64,
    grid_phase_ms: f64,
    first_sound_ms: f64,
    first_beat_ms: f64,
    candidates: Vec<(f64, f64)>, // (bpm, r)
}

fn main() {
    let mut json = false;
    let mut interactive = false;
    let mut files = Vec::new();
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--json" => json = true,
            "-i" | "--interactive" => interactive = true,
            "-h" | "--help" => {
                println!("用法: bpm-offset [--json] <音频文件>...");
                println!("      bpm-offset            (无参数双击/终端运行进入交互模式)");
                println!("输出 BPM、第一拍延迟 (ms) 和节拍网格相位 (ms)。");
                println!("支持 MP3/WAV/FLAC/OGG Vorbis, 无需 ffmpeg。");
                return;
            }
            _ => files.push(arg),
        }
    }
    // 双击 exe (无参数且连着终端) 直接进交互模式, 窗口不会一闪而过
    if interactive || (files.is_empty() && std::io::IsTerminal::is_terminal(&std::io::stdin())) {
        run_interactive(json);
        return;
    }
    if files.is_empty() {
        eprintln!("用法: bpm-offset [--json] <音频文件>...");
        exit(2);
    }
    if !run_files(&files, json) {
        exit(1);
    }
}

/// 逐个分析并打印, 返回是否全部成功。
fn run_files(files: &[String], json: bool) -> bool {
    let mut failed = false;
    let mut json_items = Vec::new();
    for file in files {
        match decode(Path::new(file)).and_then(|y| analyze(&y)) {
            Ok(r) => {
                if json {
                    json_items.push(report_json(file, &r));
                } else {
                    print_report(file, &r);
                }
            }
            Err(e) => {
                eprintln!("{file}: 失败 - {e}");
                failed = true;
            }
        }
    }
    if json {
        println!("[{}]", json_items.join(","));
    }
    !failed
}

fn print_report(file: &str, r: &Report) {
    println!("{file}");
    println!(
        "  BPM {:.1}  (半速 {:.1} / 倍速 {:.1}, 自相关 r={:.3})",
        r.bpm,
        r.bpm / 2.0,
        r.bpm * 2.0,
        r.confidence
    );
    println!(
        "  第一拍 {:.1} ms  (网格相位 {:.1} ms, 第一声 {:.1} ms, 时长 {:.2}s)",
        r.first_beat_ms, r.grid_phase_ms, r.first_sound_ms, r.duration_s
    );
    println!(
        "  候选: {}",
        r.candidates
            .iter()
            .map(|(b, c)| format!("{b:.1} (r={c:.3})"))
            .collect::<Vec<_>>()
            .join(", ")
    );
}

fn report_json(file: &str, r: &Report) -> String {
    format!(
        "{{\"file\":{},\"duration_s\":{:.2},\"bpm\":{:.1},\"half_bpm\":{:.1},\"double_bpm\":{:.1},\"confidence_r\":{:.3},\"grid_phase_ms\":{:.1},\"first_sound_ms\":{:.1},\"first_beat_ms\":{:.1},\"candidates\":[{}]}}",
        json_str(file),
        r.duration_s,
        r.bpm,
        r.bpm / 2.0,
        r.bpm * 2.0,
        r.confidence,
        r.grid_phase_ms,
        r.first_sound_ms,
        r.first_beat_ms,
        r.candidates
            .iter()
            .map(|(b, c)| format!("{{\"bpm\":{b:.1},\"r\":{c:.3}}}"))
            .collect::<Vec<_>>()
            .join(",")
    )
}

/// 交互模式: 拖入/粘贴文件路径回车分析, 可连续测多首。
fn run_interactive(mut json: bool) {
    use std::io::Write;
    println!("bpm-offset 交互模式");
    println!("把音频文件拖进窗口 (或粘贴路径) 后回车; 输入 json 切换 JSON 输出, q 退出。");
    let stdin = std::io::stdin();
    loop {
        print!("\n音频文件> ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        if stdin.read_line(&mut line).unwrap_or(0) == 0 {
            println!();
            break; // EOF / Ctrl+Z
        }
        let line = line.trim().trim_start_matches('\u{feff}');
        match line.to_ascii_lowercase().as_str() {
            "" => continue,
            "q" | "quit" | "exit" => break,
            "help" | "?" => {
                println!("拖入/粘贴一个或多个文件路径回车分析; json 切换输出格式; q 退出。");
                continue;
            }
            "json" => {
                json = !json;
                println!("JSON 输出: {}", if json { "开" } else { "关" });
                continue;
            }
            _ => {}
        }
        run_files(&parse_paths(line), json);
    }
}

/// 解析一行输入里的路径: 有引号按引号分段 (拖入多个文件), 无引号整行当一个路径。
fn parse_paths(line: &str) -> Vec<String> {
    if !line.contains('"') {
        return vec![line.trim_matches('\'').to_string()];
    }
    let mut paths = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('"') {
        rest = &rest[start + 1..];
        match rest.find('"') {
            Some(end) => {
                paths.push(rest[..end].to_string());
                rest = &rest[end + 1..];
            }
            None => break,
        }
    }
    paths
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---------- 解码 ----------

/// 用 symphonia 解码为单声道、SR 采样率。支持 MP3/WAV/FLAC/OGG Vorbis。
fn decode(path: &Path) -> Result<Vec<f32>, String> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::errors::Error;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;

    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| format!("不支持的格式: {e}"))?;
    let track = format.default_track(TrackType::Audio).ok_or("没有音频轨")?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or("缺音频编码参数")?;
    // gapless 默认开: 裁掉 MP3 编解码延迟, 时间线和 ffmpeg/播放器一致
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| format!("不支持的编码: {e}"))?;

    let (mut mono, mut rate) = (Vec::new(), 0);
    let mut interleaved: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(Error::ResetRequired) => break,
            Err(e) => return Err(e.to_string()),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = decoded.spec();
                rate = spec.rate();
                let channels = spec.channels().count().max(1);
                interleaved.clear();
                decoded.copy_to_vec_interleaved(&mut interleaved);
                mono.extend(
                    interleaved
                        .chunks_exact(channels)
                        .map(|f| f.iter().sum::<f32>() / channels as f32),
                );
            }
            Err(Error::DecodeError(_) | Error::IoError(_)) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    if mono.is_empty() || rate == 0 {
        return Err("没解出音频".into());
    }
    Ok(resample(mono, rate))
}

fn resample(y: Vec<f32>, rate: u32) -> Vec<f32> {
    if rate == SR || y.is_empty() {
        return y;
    }
    let n = (y.len() as u64 * SR as u64 / rate as u64) as usize;
    (0..n)
        .map(|i| {
            let pos = i as f64 * rate as f64 / SR as f64;
            let j = pos as usize;
            let frac = (pos - j as f64) as f32;
            let a = y[j.min(y.len() - 1)];
            let b = y[(j + 1).min(y.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

// ---------- 分析 ----------

fn analyze(y: &[f32]) -> Result<Report, String> {
    if y.len() < FRAME * 4 {
        return Err("音频太短".into());
    }
    let env = onset_envelope(y);
    let candidates = tempo_candidates(&env);
    let &(mut bpm, confidence) = candidates.first().ok_or("没找到稳定节拍")?;
    // 接近整数时吸附 (电子/Vocaloid 曲基本都是整数 BPM)
    if (bpm - bpm.round()).abs() < 0.35 {
        bpm = bpm.round();
    }
    let grid_phase_ms = grid_phase_ms(&env, bpm);
    let period_ms = 60000.0 / bpm;
    let peak = y.iter().fold(0.0f32, |m, &s| m.max(s.abs())).max(1e-9);
    let first_sound_ms =
        y.iter().position(|s| s.abs() > 0.01 * peak).unwrap_or(0) as f64 / SR as f64 * 1000.0;
    // 第一拍: 不早于第一声前半拍的第一个网格拍点
    let k = ((first_sound_ms - period_ms / 2.0 - grid_phase_ms) / period_ms).ceil();
    let mut first_beat_ms = grid_phase_ms + k * period_ms;
    if first_beat_ms < -15.0 {
        first_beat_ms += period_ms;
    }
    let first_beat_ms = first_beat_ms.max(0.0);
    Ok(Report {
        duration_s: y.len() as f64 / SR as f64,
        bpm,
        confidence,
        grid_phase_ms,
        first_sound_ms,
        first_beat_ms,
        candidates: candidates.into_iter().take(5).collect(),
    })
}

/// 谱通量 onset 包络: 每帧频谱正变化量之和。
fn onset_envelope(y: &[f32]) -> Vec<f32> {
    let window: Vec<f32> = (0..FRAME)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (FRAME - 1) as f32).cos())
        .collect();
    let n_frames = 1 + (y.len() - FRAME) / HOP;
    let mut prev_mag = vec![0.0f32; FRAME / 2 + 1];
    let mut env = Vec::with_capacity(n_frames - 1);
    let mut re = vec![0.0f32; FRAME];
    let mut im = vec![0.0f32; FRAME];
    for f in 0..n_frames {
        for i in 0..FRAME {
            re[i] = y[f * HOP + i] * window[i];
            im[i] = 0.0;
        }
        fft(&mut re, &mut im);
        let mut flux = 0.0f32;
        for i in 0..=FRAME / 2 {
            let mag = (re[i] * re[i] + im[i] * im[i]).sqrt();
            flux += (mag - prev_mag[i]).max(0.0);
            prev_mag[i] = mag;
        }
        if f > 0 {
            env.push(flux);
        }
    }
    env
}

/// 迭代基-2 FFT (原地, 长度须为 2 的幂)。
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for chunk in (0..n).step_by(len) {
            let (mut cwr, mut cwi) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (chunk + k, chunk + k + len / 2);
                let (vr, vi) = (re[b] * cwr - im[b] * cwi, re[b] * cwi + im[b] * cwr);
                re[b] = re[a] - vr;
                im[b] = im[a] - vi;
                re[a] += vr;
                im[a] += vi;
                (cwr, cwi) = (cwr * wr - cwi * wi, cwr * wi + cwi * wr);
            }
        }
        len <<= 1;
    }
}

/// 自相关峰值 -> 候选 (bpm, r), 按得分排序。40-240 BPM。
fn tempo_candidates(env: &[f32]) -> Vec<(f64, f64)> {
    let mean = env.iter().sum::<f32>() / env.len() as f32;
    let e: Vec<f32> = env.iter().map(|v| v - mean).collect();
    let norm: f32 = e.iter().map(|v| v * v).sum();
    if norm == 0.0 {
        return Vec::new();
    }
    let hop_t = HOP as f64 / SR as f64;
    let lo = ((60.0 / 240.0 / hop_t) as usize).max(2);
    let hi = ((60.0 / 40.0 / hop_t) as usize).min(e.len().saturating_sub(2));
    let ac = |lag: usize| -> f64 {
        e.iter().zip(&e[lag..]).map(|(a, b)| a * b).sum::<f32>() as f64 / norm as f64
    };
    let mut cands: Vec<(f64, f64, f64)> = Vec::new(); // (bpm, r, score)
    let (mut prev, mut cur) = (ac(lo - 1), ac(lo));
    for lag in lo..hi {
        let next = ac(lag + 1);
        if cur >= prev && cur >= next {
            // 抛物线插值细化周期
            let denom = prev - 2.0 * cur + next;
            let shift = if denom != 0.0 {
                0.5 * (prev - next) / denom
            } else {
                0.0
            };
            let bpm = 60.0 / ((lag as f64 + shift) * hop_t);
            // 先验: 偏好 130 BPM 附近, 压半速/三倍速歧义 (sigma=0.8 个八度)
            let prior = (-0.5 * ((bpm / 130.0).log2() / 0.8).powi(2)).exp();
            cands.push((bpm, cur, cur * prior));
        }
        (prev, cur) = (cur, next);
    }
    cands.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());
    let mut kept: Vec<(f64, f64)> = Vec::new();
    for (bpm, r, _) in cands {
        if kept.iter().all(|(k, _)| (bpm / k - 1.0).abs() > 0.02) {
            kept.push((bpm, r));
        }
    }
    kept
}

/// 给定 BPM 下拟合节拍网格相位 (-半拍 ~ 半拍, ms)。
fn grid_phase_ms(env: &[f32], bpm: f64) -> f64 {
    // env[j] 对应第 j+1 帧中心时刻
    let t0 = (HOP + FRAME / 2) as f64 / SR as f64;
    let hop_t = HOP as f64 / SR as f64;
    let at = |t: f64| -> f64 {
        let pos = (t - t0) / hop_t;
        if pos <= 0.0 {
            return env[0] as f64;
        }
        let j = pos as usize;
        if j + 1 >= env.len() {
            return *env.last().unwrap() as f64;
        }
        let frac = pos - j as f64;
        env[j] as f64 + (env[j + 1] as f64 - env[j] as f64) * frac
    };
    let period = 60.0 / bpm;
    let duration = t0 + env.len() as f64 * hop_t;
    let (mut best_score, mut best_phase) = (f64::MIN, 0.0);
    let mut phase_ms = 0.0;
    while phase_ms < period * 1000.0 {
        let (mut sum, mut count, mut t) = (0.0, 0u32, phase_ms / 1000.0);
        while t < duration {
            sum += at(t);
            count += 1;
            t += period;
        }
        let score = sum / count.max(1) as f64;
        if score > best_score {
            (best_score, best_phase) = (score, phase_ms);
        }
        phase_ms += 0.5;
    }
    // 归一化到 (-半拍, 半拍]: 贴近周期末尾的相位等价于小的负相位
    if best_phase > period * 500.0 {
        best_phase -= period * 1000.0;
    }
    best_phase
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click_track(bpm: f64, offset_s: f64, seconds: f64) -> Vec<f32> {
        let mut y = vec![0.0f32; (SR as f64 * seconds) as usize];
        let click_len = (SR as f64 * 0.03) as usize;
        let mut beat = offset_s;
        while beat < seconds - 0.1 {
            let start = (beat * SR as f64) as usize;
            for i in 0..click_len {
                let t = i as f32 / SR as f32;
                y[start + i] += (2.0 * std::f32::consts::PI * 1000.0 * t).sin() * (-t * 80.0).exp();
            }
            beat += 60.0 / bpm;
        }
        y
    }

    #[test]
    fn detects_128_bpm_with_250ms_offset() {
        let r = analyze(&click_track(128.0, 0.25, 30.0)).unwrap();
        assert!((r.bpm - 128.0).abs() < 1.0, "bpm={}", r.bpm);
        assert!(
            (r.first_beat_ms - 250.0).abs() < 15.0,
            "first={}",
            r.first_beat_ms
        );
    }

    #[test]
    fn detects_170_bpm_after_four_silent_beats() {
        let r = analyze(&click_track(170.0, 4.0 * 60.0 / 170.0, 60.0)).unwrap();
        assert!((r.bpm - 170.0).abs() < 1.0, "bpm={}", r.bpm);
        assert!(
            (r.first_beat_ms - 1411.8).abs() < 15.0,
            "first={}",
            r.first_beat_ms
        );
    }

    #[test]
    fn parses_dragged_paths() {
        assert_eq!(
            parse_paths(r#""C:\a b\song.mp3""#),
            vec![r"C:\a b\song.mp3"]
        );
        assert_eq!(
            parse_paths(r#""a.mp3" "b c.wav""#),
            vec!["a.mp3", "b c.wav"]
        );
        assert_eq!(parse_paths("plain path.mp3"), vec!["plain path.mp3"]);
    }

    #[test]
    fn detects_90_bpm_from_zero() {
        let r = analyze(&click_track(90.0, 0.0, 30.0)).unwrap();
        assert!((r.bpm - 90.0).abs() < 1.0, "bpm={}", r.bpm);
        assert!(r.first_beat_ms < 15.0, "first={}", r.first_beat_ms);
    }
}

# bpm-offset

输入一个音频文件，自动识别 BPM 和第一拍延迟（offset，毫秒）。

只有一个依赖的 Rust 小工具：[symphonia](https://github.com/pdeljanov/Symphonia) 纯 Rust 解码（MP3/WAV/FLAC/OGG Vorbis），FFT、自相关、网格拟合全部手写，无需 ffmpeg。

## 用法

```sh
bpm-offset song.mp3
bpm-offset song1.mp3 song2.wav
bpm-offset --json song.mp3
```

无参数运行（或双击 exe）进入**交互模式**：把音频文件拖进窗口回车即可，可连续测多首；输入 `json` 切换 JSON 输出，`q` 退出。

输出示例：

```text
song.mp3
  BPM 170.0  (半速 85.0 / 倍速 340.0, 自相关 r=0.746)
  第一拍 1425.3 ms  (网格相位 13.5 ms, 第一声 1425.1 ms, 时长 159.53s)
  候选: 170.0 (r=0.746), 85.0 (r=0.807), ...
```

- **BPM**：主估计值；半速/倍速是同一脉冲的另一种记法，候选列表按得分排序。
- **第一拍**：从文件起点到第一个拍点的距离。前面有整拍静音时会把静音算进去。
- **网格相位**：节拍网格相对文件起点的相位（-半拍 ~ 半拍）。谱面 offset 若按相位填，用这个。

## 原理

谱通量 onset 包络 → 自相关找周期（抛物线插值细化，先验压半速/倍速歧义）→ 节拍网格相位拟合。接近整数的 BPM 会吸附到整数。

## 构建

```sh
cargo build --release
# 本机自用可再加原生指令集:
# RUSTFLAGS="-C target-cpu=native" cargo build --release
```

release 配置已开 fat LTO、单 codegen-unit、strip、panic=abort。

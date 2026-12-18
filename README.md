# Picoli

在本机压缩 JPEG、PNG 和 Word 文档中的图片。原生 CLI 和网页使用同一套 Rust 压缩核心。网页下载应用和 WebAssembly（WASM）后，在浏览器内处理文件，不上传原图或文档。

**[在线压缩图片](https://clddup.github.io/picoli/image/) · [压缩 Word 文档](https://clddup.github.io/picoli/word/) · [查看线上版本](https://clddup.github.io/picoli/version.json)**

| 要做什么 | 从哪里开始 |
| --- | --- |
| 压缩本地图片、查看候选和误差 | 本页的 [CLI](#cli) |
| 将压缩核心接入其他应用 | [WebAssembly](#webassembly) |
| 修改算法、检查体积与速度 | [压缩流程与实测](docs/compression.md) · [测试与基准](scripts/README.md) |
| 开发网页、处理 DOCX 或发布到 Pages | [site 分支](https://github.com/clddup/picoli/tree/site#readme) |

`main` 维护算法、CLI 和 WASM 包。`site` 是独立的 Vue 应用，用 `core-ref.json` 固定核心提交。更新 `main` 不会自动更换网站上的引擎。

## 压缩行为

- 默认保留格式和像素尺寸，不裁剪、不缩放。原文件也参与选择，找不到更小的合格结果时保留原文件。损坏或不支持的输入会报错。
- 压缩可能改变颜色和细节，**输出 PNG 也可能经过有损量化**。透明 PNG 逐像素保留 Alpha 和完全透明像素的隐藏 RGB。
- 强度为 0–100，默认 50。数值越高，允许的误差越大；它既不是画质百分比，也不是目标节省比例。**0 仍尝试压缩**，并不要求输出文件与输入逐字节相同。
- 浏览器可选「自动择优（允许 JPEG）」。仅完全不透明的 PNG 有机会转换，且 JPEG 必须通过误差检查并小于压缩后的 PNG。CLI 的 `optimize` 不转换格式。
- 支持常见静态 JPEG 和 PNG，单图输入上限 256 MiB，实际还受解码工作集限制。CMYK JPEG、16 位 PNG、APNG 和部分色彩或方向元数据不受支持。支持的 JPEG EXIF 可能随文件保留，压缩不能替代隐私清理。

## 构建

需要 Git、rustup 和 C 编译器。Rust 版本见 [rust-toolchain.toml](rust-toolchain.toml)，依赖由 [Cargo.lock](Cargo.lock) 锁定。PNG 压缩会构建 C 库 libdeflate。

```sh
git clone https://github.com/clddup/picoli.git
cd picoli
cargo build --locked --release -p picoli-cli --bin picoli
```

## CLI

先用仓库里的合成 JPG 试跑。**输出目录必须尚不存在**，重复运行请换目录名。

```sh
./target/release/picoli optimize scripts/fixtures/photo-noise.jpg output/example

# 第二个示例：将 photo.png 换成自己的输入文件
./target/release/picoli optimize photo.png output/my-photo --strength 50 --jobs 4 --memory-mib 512
```

取用 `selected.jpg` 或 `selected.png`。同目录还会写入候选文件和 `report.json`，所以目录总大小不等于压缩结果大小。原图不会被覆盖。

| 参数 | 含义 |
| --- | --- |
| `--strength` | 整数 0–100，默认 50。对文字或线条敏感时，先降低强度再对比细节。 |
| `--jobs` | 正整数。默认取可用并行度和 4 的较小值，实际并发还受预算约束。 |
| `--memory-mib` | 64–4096 MiB。省略时取可用内存的一半、物理内存的四分之一和 2 GiB 的最小值。可检测到可用内存时，手动值也不超过其一半。 |

报告中比较 `source.bytes` 和 `selected.bytes` 即可判断节省量。`selected.score` 是算法误差指标，不是人眼评分。`threads` 是实际线程数，`resource_plan` 是工作集估算，不是峰值内存。`candidates` 只列保留的候选，`rejected_profiles` 不含提前跳过的配置。

`baseline` 是历史对照实验；它的 `--target-bytes` 不适用于 `optimize`。查看完整命令：`./target/release/picoli --help`。

## WebAssembly

在仓库根目录使用 [打包脚本](scripts/build-wasm-package.sh)。除原生构建工具外，还需要 Bash、Node.js（CI 使用 24）、Python 3.11+、支持 WASM 的 Clang、`llvm-ar` 和 Binaryen 的 `wasm-opt`。脚本通过 rustup 安装对应目标，并按锁文件匹配 `wasm-bindgen-cli`。首次构建需要联网。

```sh
bash scripts/build-wasm-package.sh
node scripts/package-wasm.mjs verify target/wasm-pkg "$(git rev-parse HEAD)"
node crates/picoli-wasm/tests/wasm-smoke.mjs
node scripts/wasm-bench.mjs smoke
```

默认产物位于 `target/wasm-pkg/`，包括 JS 绑定、类型、WASM、`core-version.json` 和许可文件。自定义路径时导出绝对路径 `WASM_PACKAGE_DIR`，并将 `verify` 的目录参数改为该路径。macOS 若系统编译器不支持 WASM，可在构建前设置 `CC_wasm32_unknown_unknown` 和 `AR_wasm32_unknown_unknown` 指向 LLVM 的 `clang` 和 `llvm-ar`。

将包作为静态资源提供。下面的模块与 `picoli_wasm.js` 同目录，运行环境需支持 WASM SIMD；同步压缩建议放在 Web Worker 中。

```js
import init, { compress_experimental } from './picoli_wasm.js';

await init();

export function compress(bytes, strength = 50) {
  return compress_experimental(bytes, strength); // Uint8Array → Uint8Array
}
```

| 导出 | 用途 |
| --- | --- |
| `compress_experimental(bytes, strength?, memoryMiB?)` | 默认同格式压缩；省略预算时根据单张图片估算，手动值至少 16 MiB。 |
| `compress_with_policy(bytes, strength, memoryMiB, policy)` | 策略为 `'preserve'` 或 `'allow-jpeg'`。自动预算传 `undefined`；允许转换时按输出签名确定 MIME 和扩展名。 |
| `compression_memory_plan(bytes)` | 返回 JSON 字符串，包含格式、尺寸、所需字节和建议预算；头部预检不代表完整文件可解码。 |

接入方应捕获异常并提示用户。`baseline_encode` 和 `baseline_capabilities` 用于基线与诊断，不是默认压缩入口。完整签名见 [WASM 绑定](crates/picoli-wasm/src/lib.rs)。

## 开发与验证

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked -p picoli-cli --example ratio_probe
node --test scripts/wasm-bench.test.mjs
```

[核心 CI](.github/workflows/core.yml) 与 [WASM 打包工作流](.github/workflows/wasm-package.yml) 分开验证。算法改动应同时检查实际输出字节、解码质量和耗时；具体命令见 [测试与基准](scripts/README.md)。

## 许可证与第三方代码

Picoli 采用 [GNU GPL v3.0](LICENSE)（`GPL-3.0-only`）。

本项目直接包含以下开源项目的源码，并进行了本地修改：

- [jpeg-encoder](https://github.com/vstroebel/jpeg-encoder)：JPEG 编码，许可证为 `(MIT OR Apache-2.0) AND IJG`。
- [zune-jpeg](https://github.com/etemesi254/zune-image/tree/dev/crates/zune-jpeg)：JPEG 解码，许可证为 `MIT OR Apache-2.0 OR Zlib`。
- [libdeflater](https://github.com/libdeflater/libdeflater)：libdeflate 的 Rust 包装，许可证为 `Apache-2.0`。
- [libdeflate-sys](vendor/libdeflate-sys) 和 [libdeflate](https://github.com/ebiggers/libdeflate)：Rust 绑定与 C 压缩库，分别采用 `Apache-2.0` 和 `MIT`。本地修改涉及 PNG 打包时的匹配搜索、初始成本估算和 WASM SIMD。

PNG 编解码还使用 `png`、`miniz_oxide`。Picoli 在这些上游实现的基础上增加图片分析、量化与候选搜索、误差约束和结果选择。

第三方代码保留各自的许可证。来源、版本、本地修改和 IJG 致谢见 [第三方代码与许可说明](THIRD-PARTY-NOTICES.md)。

# 核心构建、回归与压缩诊断

从 `main` 根目录运行以下命令。只需压缩一张图时，使用 [CLI](../README.md#cli)。网页和 DOCX 的测试在 [site 分支](https://github.com/clddup/picoli/tree/site/scripts)。

## 选择检查方式

| 问题 | 使用 | 不回答什么 |
| --- | --- | --- |
| 构建包与指定提交一致吗？ | `package-wasm.mjs verify` | 不能单靠哈希证明下载来源可信 |
| WASM 能加载并压缩吗？ | `crates/picoli-wasm/tests/wasm-smoke.mjs` | 不是实际浏览器界面测试 |
| 固定样本有回归吗？ | `wasm-bench.mjs smoke` | 不是大图吞吐或内存测试 |
| 两个版本的体积、误差和耗时差多少？ | `record` + `compare` | 不是人眼盲测 |
| 一张图为什么没变小？ | `ratio_probe` | 诊断搜索不等于默认流程 |

## 构建和校验

先按 [WebAssembly 环境说明](../README.md#webassembly) 安装工具。打包脚本从指定的 Rust 工具链和锁文件读取版本，默认构建当前源码，生成独立的 web 目标包。

```sh
bash scripts/build-wasm-package.sh
node scripts/package-wasm.mjs verify target/wasm-pkg "$(git rev-parse HEAD)"
node --test scripts/wasm-bench.test.mjs
node crates/picoli-wasm/tests/wasm-smoke.mjs
node scripts/wasm-bench.mjs smoke
```

- `CORE_SOURCE_DIR` 指向待构建的核心源码，`WASM_PACKAGE_DIR` 指向输出包。分离源码与打包工具时请用绝对路径，校验时传**源码提交**而非脚本提交。基准脚本也支持 `--wasm-package-dir DIR`。
- `core-version.json` 记录 `coreSha`、`build.recipeSha`、源和脚本工作区状态、工具版本、编译参数及文件摘要。`verify` 会检查文件清单、哈希、锁文件与绑定；发布包加 `--require-clean` 并使用可信的构建来源。
- 基准报告优先使用通过校验的包清单。没有清单时，当前 Git 版本不能证明已有 WASM 从哪份源码构建。历史结果应同时保留包哈希、运行环境和构建记录。

## WASM 回归

[测试集](wasm-bench-fixtures.mjs) 固定为 4 张生成的 PNG 和 1 张[合成 JPEG](fixtures/photo-noise.jpg)，均为 96 × 64，覆盖噪声、渐变、线条和透明度。每张运行强度 0、50、100，共 15 项。不会扫描用户目录或读取私有样本。

每项检查格式、尺寸、输出不大于输入、重复调用字节一致、逐像素 Alpha、完全透明处的隐藏 RGB，以及 8 位 RGB 的 RMSE ≤ 64。强度 0 也允许重新编码；历史基准里部分输出与输入等大，不表示现在要求字节直通。输入 PNG 由 Node 解包；输入 JPEG 与结果借助核心的 `baseline_encode` 解码转 PNG 再检查，**不是两个独立解码器的交叉验证**。RMSE 上限只拦截明显异常。

`smoke` 对照[仓库体积基线](fixtures/wasm-size-baseline.json)。该文件记录的是检出 `3be3759` 时已有 WASM 的测量结果，未证明二进制源码版本，不含历史测速。脚本不会自动刷新它。更新时要审查样本哈希、版本来源和每项字节变化，不要为了让失败消失直接覆盖基线。

### 对比两个版本

```sh
mkdir -p output
# 先选中旧版包
node scripts/wasm-bench.mjs record --baseline output/before.json

# 构建新版或切换 WASM_PACKAGE_DIR 后再运行
node scripts/wasm-bench.mjs compare --baseline output/before.json --output output/after.json
```

报告文件必须是新路径。文件名不选择 Git 版本，建议另存两份实测包。测试实现、输入、强度、参考像素或尺寸不匹配时，比较会失败。运行环境和重复次数不同会产生警告。

- **体积**：相对基线单项允许增长 `max(基线字节 × 2%, 64 B)`，仍不得大于原图。手动比较加 `--max-size-percent 0 --max-size-bytes 0` 可禁止任何增长。
- **时间**：默认只报告，不阻止通过。普通模式预热 1 次、测 5 次，`smoke` 测 2 次。`--warmups` 和 `--runs` 各接受 1–100；仅在稳定环境中用例如 `--max-time-percent 30` 限制每项中位耗时涨幅。
- **范围**：仅计同步 `compress_experimental`，含 JS 与 WASM 间传输，不含初始化、夹具生成、校验、界面与 Worker 调度。线性内存容量不是峰值 RSS。误差变化应单独复核。

## 原生诊断

[ratio_probe](../crates/picoli-cli/examples/ratio_probe.rs) 从指定路径读取文件，按行输出 JSON。报告包含路径，不要提交私有文件名、样本和原始报告。

```sh
cargo build --locked --release -p picoli-cli --example ratio_probe
./target/release/examples/ratio_probe production 50 scripts/fixtures/photo-noise.jpg
# 先按主 README 的 CLI 示例生成 output/example/selected.jpg
./target/release/examples/ratio_probe verify 50 scripts/fixtures/photo-noise.jpg output/example/selected.jpg
# 换成自己的 PNG 文件
./target/release/examples/ratio_probe profiles 50 photo.png
```

- `production`：按单图自动预算调用同格式核心。`elapsed_ms` 只计核心调用；之后重新解码并验证尺寸、格式、透明度、字节上限和三项误差。支持一次传多个输入。
- `verify`：仅接收一对原图和结果，检查同格式约束；不适合验证 PNG 转 JPEG 的结果。
- `profiles`：仅 PNG。分别试算无损、预测和多档调色板任务，对比收尾前后的 `before_bytes` 与 `output_bytes`。会重复准备和收尾，不能用它的时间估计产品性能，也不代表穷尽所有可能编码。

如需定位更细的差异，可运行默认跳过的本地实验。输入路径和强度只对该命令生效：

```sh
PICOLI_RATIO_INPUT=photo.png PICOLI_RATIO_STRENGTH=50 PICOLI_RATIO_COLORS=256,128 \
  cargo test --locked --release -p picoli-core quality::ratio_tests::inspect_palette_grid -- --ignored --nocapture
PICOLI_RATIO_INPUT=photo.png PICOLI_RATIO_STRENGTH=50 \
  cargo test --locked --release -p picoli-core quality::ratio_tests::inspect_predictive_steps -- --ignored --nocapture
PICOLI_RATIO_INPUT=photo.png PICOLI_RATIO_STRENGTH=50 \
  cargo test --locked --release -p picoli-core quality::ratio_tests::compare_packing_levels -- --ignored --nocapture
```

调色板实验还可用 `PICOLI_RATIO_MAPPING=approx` 和 `PICOLI_RATIO_COHERENCES=4608,5120` 缩小搜索范围。诊断开销不计入正式测速。

## 如何报告结果

先固定输入清单、哈希、强度、格式策略和预算。按输入逐一比对结果，记录变小、不变、变大、失败和质量变化的数量。测速时固定机器与编译配置，交替跑新旧版，不与构建或其他基准重叠。按 PNG、JPEG 分组后再看整体，区分以下指标：

| 指标 | 计算 | 方向 |
| --- | --- | --- |
| 输出体积 | 选中文件字节数之和 | 越小越好 |
| 比旧版额外节省 | 旧版输出字节 − 新版输出字节 | 正数表示变小 |
| 相对原图节省比例 | 1 − 总输出字节 / 总输入字节 | 越大越好 |
| 耗时降低比例 | 1 − 新版耗时 / 旧版耗时 | 正数表示更快 |

公开结果示例见 [压缩流程与实测](../docs/compression.md)。原始报告保存在被忽略的 `output/`，输入保存在 `samples/` 或仓库之外。

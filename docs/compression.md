# 压缩流程与实测

[用户入口](../README.md) · [回归与诊断命令](../scripts/README.md) · [网页接入](https://github.com/clddup/picoli/tree/site#readme)

Picoli 在误差约束内寻找更小的完整文件。它不会为凑指定字节数放宽约束，也不承诺找到所有可能编码中的最优解。搜索有提前停止、抽样估价和内存限制；估价决定哪些方案值得编码，最终选择看实际字节。

## 一次压缩经过哪些模块

| 阶段 | 入口 | 行为 |
| --- | --- | --- |
| 输入和预算 | [lib.rs](../crates/picoli-core/src/lib.rs)、[resources.rs](../crates/picoli-core/src/resources.rs) | 识别格式、检查尺寸及元数据、估算工作集，解码成共享参考图。头部预检不能替代完整解码。 |
| 图像分析 | [analysis](../crates/picoli-core/src/analysis.rs) | 算出亮度、色差、内容权重与频谱。计入透明度后按图缓存总权重，供不同候选复用。 |
| 候选搜索 | [quality/pipeline.rs](../crates/picoli-core/src/quality/pipeline.rs) | 原文件先作为候选；按输入格式生成新方案，对当前最优结果继续编码优化。 |
| 筛选与回退 | [quality.rs](../crates/picoli-core/src/quality.rs) | 三项误差都要达标。先比较字节数，再比较综合误差 `loss` 和候选 ID。不能把 `loss` 单独当作准入条件。 |
| 交付 | [CLI](../crates/picoli-cli/src/optimize.rs)、[WASM](../crates/picoli-wasm/src/lib.rs) | CLI 写文件与报告；WASM 返回字节。两者都不要求压缩核心知道输入路径。 |

`SearchExecutor` 将调度与决策分开。CLI 使用 Rayon 并行试算，按固定顺序采纳结果，不让哪个线程先结束决定赢家。WASM 单次压缩串行执行；网页可以用多个 Worker 同时处理不同文件。并行试算可能做额外工作，更多线程不一定更快。[一致性测试](../crates/picoli-cli/tests/consistency.rs) 对照单线程、多线程与核心输出。

## 强度与质量

令 `f = (strength / 50)⁴`。全图加权像素误差、加权边缘误差和最差局部误差的上限分别为 `64f`、`16f` 和 `512f`。强度 0 时三者上限均为 0，仍可以通过改变滤波、压缩流或扫描布局减小文件。指标为零不代表所有元数据和编码字节不变。

- 局部误差按 16 × 16 区域计算，避免大面积简单背景掩盖局部错误。对不可能达标的候选可提前停止，不能仅凭局部的临时平均值淘汰。
- 透明图在黑、灰、白背景上评分。Alpha 和完全透明像素的隐藏 RGB 另行检查，不以背景合成后的分数代替。
- 这些指标用于筛选候选，未经人眼等价性校准。文字、渐变、细线及印章应对照原图复核；二维码需实际扫码。没有独立竞品验收结论。

## PNG

1. [候选生成](../crates/picoli-core/src/quality/png_candidates.rs) 共享颜色直方图，从多到少尝试调色板大小，并根据图像特征和搜索结果考虑预测编码、灰度或无损路径。不是每张图都跑完所有配置。
2. [调色板训练](../crates/picoli-core/src/palette/histogram/training.rs) 复用初始种子；训练与[像素映射](../crates/picoli-core/src/palette/mapper.rs) 共用[最近色计算](../crates/picoli-core/src/palette/nearest.rs)。映射可以偏好邻居颜色以减少索引变化，但仍受原误差限制。部分输出还会尝试[调色板微调](../crates/picoli-core/src/palette_refit.rs)。
3. [收尾流程](../crates/picoli-core/src/quality/png_finish.rs) 可尝试索引重排、小图分组滤波和 [libdeflate 重压缩](../crates/picoli-core/src/png_deflate.rs)。前两项不是必经步骤。适合做邻接图重排的不透明调色板候选跳过重复的前缀滤波搜索。
4. [邻接图重排](../crates/picoli-core/src/png_rate/graph.rs) 同时改变索引流和调色板，不用于带 `tRNS` 的图。快速估计仅有微弱优势时，比较重排前后的实际压缩流长度，平局保留原布局。重排不引入新的像素失真，不代表之前的量化无损。

## JPEG

1. [采样搜索](../crates/picoli-core/src/quality/jpeg_candidates.rs) 按 4:2:0、4:2:2、4:4:4 的顺序评估，满足提前停止条件时跳过后续配置。每种采样复用一次正向离散余弦变换（FDCT），试探不同量化表和尺度。
2. [尺度搜索](../crates/picoli-core/src/jpeg_search.rs) 先扩大试探区间，再二分定位误差边界。中间试探可直接重建像素行评分，无需每次都生成完整 JPEG。
3. [收尾流程](../crates/picoli-core/src/quality/jpeg_finish.rs) 依条件调整扫描编码、亮度量化表和色度系数。修改量化或系数可能影响像素，不能与仅重排扫描的操作混为一谈。
4. [渐进式扫描](../vendor/jpeg-encoder/src/encoder/optimized_scan/successive.rs) 对同一组系数比较亮度初始扫描布局；色度在单段与两种分段方案间选择。比较包括头部、填充和转义开销，受暂存空间限制。这里只改变编码布局，不改变系数。

显式允许 JPEG 时，核心先选出 PNG，再为符合条件的不透明输入尝试 JPEG。若元数据不能安全处理、文件不够小或解码复核不合格，仍返回 PNG。此策略不属于 CLI 默认同格式基准。

## 一次优化的实测结果

2026-12-17 在同一台机器上，对比 [04f4525](https://github.com/clddup/picoli/commit/04f452513a12a87c8132eff789b086dd61db68ce) 与 [070d528](https://github.com/clddup/picoli/commit/070d5284196ad708a44982cc3fa754a160860497) 对应的优化版本。使用 release 构建的 `ratio_probe production 50`，同格式、单次核心调用串行执行。以下是本地样本的历史结果，不是浏览器提速承诺。

| 格式 | 图片数 | 原始输入（B） | 旧版输出（B） | 新版输出（B） | 额外节省（B） |
| --- | ---: | ---: | ---: | ---: | ---: |
| PNG | 104 | 38,006,726 | 12,168,218 | 12,164,328 | 3,890 |
| JPEG | 52 | 8,162,943 | 4,056,236 | 4,053,959 | 2,277 |
| 合计 | 156 | 46,169,669 | 16,224,454 | 16,218,287 | 6,167 |

**新版输出比旧版少 0.038%**。22 张变小，134 张字节不变，没有变大的样本。156 张的解码误差分数均与旧版一致；这不代表所有输入或主观画质都相同。

测速按固定清单每 4 张取 1 张，得到 20 张 PNG 和 19 张 JPEG。新旧版本交替运行各 3 轮，每轮累加核心耗时，再取各版本的中位数。不计读文件、输出复核、网页启动或下载。

| 测速范围 | 旧版耗时（ms） | 新版耗时（ms） | 耗时降低 |
| --- | ---: | ---: | ---: |
| PNG | 2,528 | 2,365 | 6.45% |
| JPEG | 2,672 | 2,496 | 6.57% |
| 全部 39 张 | 5,199 | 4,861 | 6.51% |

分组中位数不一定相加等于整轮中位数。完整样本未随仓库发布；公开测试夹具用于回归检查，不能复现这批图片的绝对数值。后续比较优先看输出字节数和耗时（越低越好），同时报告回退、变大和质量变化的数量。

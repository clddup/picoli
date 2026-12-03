# 浏览器接入

Picoli 通过 WebAssembly 在本地处理图片。构建步骤见项目 [README](../README.md#webassembly)。生成的模块位于 `web/pkg`，需要通过 HTTP 服务加载，而不是直接打开本地 HTML 文件。

## 运行 Demo

先按项目 README 构建 WASM 和绑定，然后在仓库根目录执行：

```sh
cargo fetch --locked
node scripts/build-site.mjs
python3 -I -m http.server 8080 --bind 127.0.0.1 --directory dist
```

访问 `http://127.0.0.1:8080`。页面支持拖放与批量选择、强度调整、原图／结果分界对比、原尺寸查看和单张／ZIP 下载。图片仅在本地 Worker 中处理，不发送到服务器。

页面自动适配每张图片所需的内存工作集，无需手动选择内存预算，也不弹出确认框。导入时读取 PNG/JPEG 文件头获得尺寸，不等待预览图片解码；过长或损坏的 JPEG 头无法确定尺寸时，该图片单独处理，由 Rust 核心执行最终校验。缩略图按需加载，列表复用已有节点，并将同一帧内的状态变化合并刷新。

批量调度同时考虑 CPU 核数和预估工作集，也计算复用 Worker 保留的高水位内存。当浏览器提供粗略的 `navigator.deviceMemory` 时，调度目标为其四分之一；否则采用 512 MiB 的保守目标。这个目标不是可用内存探测或单图大小上限：超过目标的图片仍单独运行，核心的自动预算、尺寸、Alpha 和压缩强度保持不变。

等待中的大图允许后面能放入剩余内存的小图补位，但补位次数有限，避免大图一直等待。移除尚未开始的任务后，Worker 不再压缩该任务；停止会终止所有活动 Worker，并将未开始的任务标为已停止。内存估算不能保证操作系统不会终止浏览器进程；Worker 能返回的运行错误会显示在对应图片上。

部署由 `.github/workflows/pages.yml` 管理。拉取请求和 `main` 更新都运行 Rust 格式、Clippy、测试，以及 WASM/前端回归检查；只有 `main` 可以发布静态产物到 `gh-pages` 和 GitHub Pages。不要手工修改 `gh-pages`；页面底部的提交号指向实际构建版本。

## 压缩接口

在 `web` 目录的 JavaScript 模块中加载绑定：

```js
import init, { compress_experimental } from './pkg/picoli_wasm.js';

await init();

export async function compress(file) {
  const input = new Uint8Array(await file.arrayBuffer());
  return compress_experimental(input);
}
```

`compress_experimental(input, strength_percent?, memory_mib?)` 返回 `Uint8Array`：

- `input`：完整 JPG 或 PNG 文件字节。
- `strength_percent`：可选整数 0–100，默认 50；0 原样返回。
- `memory_mib`：可选整数（≥ 16）；省略时按图片头信息自动适配所需工作集，不设 1024 MiB 人为上限。

输出保留输入格式和尺寸。内存不足或格式不支持时，接口抛出错误。内存预算用于估算工作集，不是浏览器进程的硬上限。

`compression_memory_plan(input)` 仅检查图片头与支持的元数据，返回包含 `width`、`height`、`format`、`required_memory_bytes` 和 `memory_mib` 的 JSON 字符串。它不会解码完整像素或证明文件数据完整；实际压缩仍会执行完整校验。

## Web Worker

压缩接口是同步的，建议放入 Dedicated Web Worker，避免阻塞页面。当前没有进度回调或协作取消接口；需要取消时终止 Worker。

Demo 使用 `engine-client.js` 和 `compress-worker.js` 调用完整压缩接口，通过可转移的 `ArrayBuffer` 传递输入和输出。中小图复用 Worker，大图完成、内存调度需要回收空闲堆，或批次结束时销毁 Worker；清空队列也会释放预览 URL。页面显示真实的文件级状态，不显示虚构的百分比进度。实际压缩超过 3 分钟时会提示继续等待，而不是立即终止；单张压缩的最终超时上限为 15 分钟，加载阶段仍限制为 3 分钟，且可随时手动停止。

`wasm-module.js` 在页面生命周期内按需获取并异步编译一次 WASM，缓存的是 `WebAssembly.Module`，不是运行实例或图片工作集。并发 Worker 和后续批次共用同一个加载 Promise；新 Worker 请求模块后，通过结构化克隆接收已编译模块，并在 Worker 内用 `initSync` 创建独立实例，不再自行请求 WASM 文件。取消单个任务不会中断其他 Worker 需要的公共模块加载；网络、编译或加载超时失败会清除缓存，允许重试。错误 MIME 或不支持流式编译时，从同一次响应读取字节后编译。

大图和批次结束时仍销毁 Worker，释放各自的线性内存。因此重复压缩不再重复获取和显式编译 WASM 模块，但仍有创建 Worker、导入 JS 绑定和实例化的开销；刷新页面后会建立新的模块缓存。

`worker.js` 保留为旧的基线编码协议示例，支持 `capabilities` 和 `baseline-encode`，不是 Demo 使用的压缩入口。

## Node 验证

运行 `node --test web/tests/*.test.mjs scripts/wasm-bench.test.mjs` 检查文件头预检、内存调度、补位公平性、删除/停止、列表节点复用及基准工具。运行 `node web/tests/wasm-smoke.mjs` 和 `node scripts/wasm-bench.mjs smoke` 检查实际 WASM；固定样本、尺寸基准和多次计时的使用方式见 [基准说明](../scripts/README.md)。Node 测试不替代浏览器交互与大图内存测试。

`smoke.mjs` 执行 Web 目标的 WASM 绑定，将基线编码结果与原生 `baseline` 报告比较：

```sh
node web/smoke.mjs input.jpg native-baseline/report.json wasm-check.json
```

输出文件必须不存在。这个脚本是 Node 中的 WASM 验证，不是浏览器测试。

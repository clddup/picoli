# Picoli Web

**[图片压缩](https://clddup.github.io/picoli/image/) · [Word 压缩](https://clddup.github.io/picoli/word/) · [线上版本](https://clddup.github.io/picoli/version.json)**

这是 `site` 分支，包含 Vue 3、TypeScript 和 Vite 构建的静态应用。图片与文档在浏览器本地处理，不上传文件。首次打开需要加载网页和 WASM。Rust 核心、原生 CLI 和 WASM 打包脚本在 [main 分支](https://github.com/clddup/picoli/tree/main#readme)。

## 使用

| 工具 | 默认行为 | 可选项 |
| --- | --- | --- |
| 图片 | 批量处理 JPG、JPEG、PNG，保持尺寸、格式和透明度，支持对比和下载 | 「自动择优（允许 JPEG）」可尝试把完全不透明的 PNG 转成 JPEG |
| Word | 仅处理 `.docx` 内 `word/media/` 中的 JPG、PNG，默认保留图片名称、格式与引用 | 「增强压缩」允许符合条件的 PNG 转 JPEG，同时更新文档中的类型和引用 |

强度范围 0–100，默认 50。强度越高，允许改变的细节越多；**0 仍会尝试减小文件**。强度不是目标节省比例。转换格式默认关闭，开启后可能更慢。JPEG 必须满足误差限制且比压缩后的 PNG 更小才会采用。透明或半透明 PNG 不转 JPEG。

- 单张图片最多 256 MiB，实际还受浏览器与解码内存限制。大图失败时先减少同时处理的文件数。压缩不能保证清除 EXIF。
- Word 不支持旧版 `.doc`、宏文档、加密或数字签名文档。不支持或压不小的图片保留原样；无法安全更新引用时不强行转换。没有体积收益时保留原文档。
- 页面不渲染 Word 排版。下载后请在目标办公软件中核对正文、页眉页脚、图片与链接，尤其是开启增强压缩时。保留原文件。

## 本地开发

使用 Node.js 24 和 npm。此分支提交了 `package-lock.json`，与 CI 一样使用 `npm ci`。下列命令假设在新目录中开始：

```sh
git clone --branch site --single-branch https://github.com/clddup/picoli.git picoli-site
cd picoli-site
npm ci
npm run check
```

`check` 包含类型检查、ESLint、格式检查和单元测试。运行网页还需要与 [core-ref.json](core-ref.json) **完全匹配**的 WASM 包，任选以下一种来源。

### 已有构建包

从可信的 Actions 运行下载 `picoli-wasm-<coreSha>-v1`，解压到独立目录，确保其根目录直接包含 `core-version.json`。可使用 [线上版本](https://clddup.github.io/picoli/version.json) 核对当前部署，但本地构建以当前分支的 `core-ref.json` 为准。

```sh
# 在 picoli-site 中，假设已解压到 .core-package/
export CORE_PACKAGE_DIR="$PWD/.core-package"
npm run dev
```

### 从锁定源码构建

没有匹配的包时，先安装 [核心构建工具](https://github.com/clddup/picoli/tree/main#webassembly)。以下示例会新建相邻的 `../picoli` 仓库；若此目录已有开发工作区，请勿直接切换它的版本，改用单独的检出目录与 `CORE_PACKAGE_DIR`。

```sh
# 从 picoli-site 目录执行，仅适用于 ../picoli 尚不存在的情况
core_sha=$(node -p "require('./core-ref.json').coreSha") &&
  git clone --branch main https://github.com/clddup/picoli.git ../picoli &&
  git -C ../picoli checkout --detach "$core_sha" &&
  (cd ../picoli && bash scripts/build-wasm-package.sh) &&
  export CORE_PACKAGE_DIR="$PWD/../picoli/target/wasm-pkg" &&
  npm run dev
```

开发服务器默认使用 `http://localhost:5173/`。`predev` 和 `prebuild` 都会运行 [prepare-core.mjs](scripts/prepare-core.mjs)，勿手动替换单个 WASM 文件。安装包和构建时使用的环境变量、常见错误见 [脚本与部署](scripts/README.md)。

## 构建与验证

在设置了 `CORE_PACKAGE_DIR` 的终端执行：

```sh
npm run check
SITE_BASE=/picoli/ npm run build
node lib/tests/wasm-smoke.mjs
node lib/tests/docx-smoke.mjs
node lib/tests/format-policy-smoke.mjs
npm run preview
```

打开 `http://localhost:4174/picoli/`。部署到域名根目录时，构建与预览均设置 `SITE_BASE=/`。请用 HTTP 服务，不要直接双击 `dist/index.html`。

## 代码导航

| 入口 | 职责 |
| --- | --- |
| [页面目录](src/page-catalog.ts)、[路由](src/router.ts) | 首页、图片和 Word 工具共用页面定义；Vite 据此生成可独立打开的静态入口。 |
| [压缩队列](src/composables/useCompressionQueue.ts) | 文件选择、批量任务、参数变化、取消与结果管理。 |
| [调度器](lib/engine-client.js)、[模块加载](lib/wasm-module.js)、[Worker](lib/compress-worker.js) | 复用编译后的 WASM 模块；按可用并发和估算内存调度不同文件。单个 WASM 调用不跨线程。 |
| [图片预检](lib/files.js)、[输出格式](lib/output-format.js) | 根据内容识别输入和实际输出，让下载扩展名与格式一致。 |
| [DOCX](lib/docx.js)、[ZIP 读写](lib/docx-archive.js)、[关系更新](lib/docx-opc.js) | 分批处理内嵌图片，按需改写相关条目、内容类型和引用。 |

## 发布与许可

推送 `site` 后，[Pages 工作流](.github/workflows/site.yml) 校验并构建锁定的核心版本，通过图片、Word 和格式策略测试后发布。切换引擎、验证线上版本和回退见 [发布说明](scripts/README.md#发布与回退)。

项目采用 [GPL-3.0-only](LICENSE)。[第三方代码说明](THIRD-PARTY-NOTICES.md) 与[线上核心依赖许可](https://clddup.github.io/picoli/third-party-licenses.txt) 可分别查阅。

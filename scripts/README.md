# 站点脚本与部署

所有命令从 `site` 分支根目录执行。首次安装和启动见 [站点 README](../README.md)。Rust 回归基准与 `ratio_probe` 属于 [main 的测试工具](https://github.com/clddup/picoli/tree/main/scripts)，不在本分支运行。

## 准备核心包

`npm run prepare:core` 执行 [prepare-core.mjs](prepare-core.mjs)。`npm run dev` 和 `npm run build` 自动先执行这一步；`npm run check` 不会替你构建或下载 WASM。

1. 读取 [core-ref.json](../core-ref.json)，依次从 `CORE_PACKAGE_DIR`、脚本位置参数、默认相邻目录 `../picoli/target/wasm-pkg` 选择包目录。
2. 核对 `coreSha`、`build.recipe`、必需文件、路径与文件 SHA-256。CI 拒绝核心或构建脚本工作区不干净的包。只能使用可信来源，哈希匹配本身不保证来源可信。
3. 重新创建 `lib/pkg/`，写入绑定、类型和 WASM；将许可、锁文件与版本清单复制到 `public/`。随后生成 `public/version.json`，记录站点提交、核心提交、工作区状态、WASM 哈希与构建时间。

`lib/pkg/`、生成的版本清单和 `dist/` 不提交。不要将手写代码放在 `lib/pkg/`，也不要靠修改清单或单独复制二进制来消除版本错误。

| 环境变量 | 作用 |
| --- | --- |
| `CORE_PACKAGE_DIR` | 已解压的核心包根目录。建议用绝对路径，并让开发和构建命令使用同一值。 |
| `SITE_BASE` | Vite 部署路径。开发默认 `/`，构建与预览默认 `/picoli/`。使用前后均带斜杠的路径。 |
| `GITHUB_SHA` | CI 的站点提交标识，本地默认从当前 Git 检出读取。不是核心版本。 |

## 测试和静态入口

```sh
npm run check
SITE_BASE=/picoli/ npm run build
node lib/tests/wasm-smoke.mjs
node lib/tests/docx-smoke.mjs
node lib/tests/format-policy-smoke.mjs
```

`check` 检查类型、代码、格式和 Node 单元测试。后三条使用准备好的真实 WASM，分别检查图片压缩、DOCX 处理和格式转换。它们不能代替真实浏览器与 Office 排版检查。

新增页面时，在 [页面目录](../src/page-catalog.ts) 登记固定路径和视图名，在 [views](../src/views) 添加对应的 `*Page.vue`。[路由](../src/router.ts) 负责运行时加载；[静态入口脚本](static-routes.mjs) 在构建时生成目录入口、`404.html` 和 `.nojekyll`。构建后直接访问和刷新 `/picoli/image/`、`/picoli/word/`，确认 JS 和 WASM 未返回 404 或 HTML。

建议发布前试一张透明 PNG、一张不透明 PNG、一张 JPEG 和一份含多张图片的 DOCX。检查默认与可选格式策略、取消后重新压缩、文件扩展名、压缩前后字节和 Word 引用。不要提交包含用户内容的样本或报告。

## 发布与回退

[site.yml](../.github/workflows/site.yml) 在面向 `site` 的 PR 上运行前端检查。发布需推送到 `site`，或在该分支手动触发工作流；PR 检查通过不表示已经上线。

1. **确定版本。** 选取已进入 `main` 且检查通过的完整 40 位提交 SHA。仅改前端时保留现有版本。核心升级时在 `core-ref.json` 更新 `coreSha`，保留 `recipe: "v1"`。
2. **验证改动。** 用匹配的包运行上面的检查和构建，审查 `git diff -- core-ref.json`。不要提交本地包、依赖或静态产物。
3. **发布。** 流程调用 [main 的 WASM 打包工作流](https://github.com/clddup/picoli/blob/main/.github/workflows/wasm-package.yml)，确认核心提交可从 `main` 到达，复用通过校验的可信包或重新构建。构建和真实引擎测试通过后，部署前再次核对 `site` 分支头，避免旧构建覆盖新版本。
4. **核验。** 在 [Actions](https://github.com/clddup/picoli/actions) 确认 `deploy` 成功。对照 [version.json](https://clddup.github.io/picoli/version.json) 的 `siteSha`、`coreSha`、`wasmSha256` 与 [core-version.json](https://clddup.github.io/picoli/core-version.json)。网页页脚的短提交号属于站点，不是引擎。
5. **回退。** 若仅引擎有问题，把 `core-ref.json` 恢复到已验证版本并重新发布；若是前端改动问题，回退相应站点提交。都应保留 Git 历史并重新检查线上版本。

## 排查常见问题

| 现象 | 处理 |
| --- | --- |
| 找不到 `core-version.json` | 确认 `CORE_PACKAGE_DIR` 指向解压后的包根，而不是其上级或单个 WASM 文件。 |
| 提示版本不匹配 | 对照包清单和本地 `core-ref.json`，不要默认相邻 `main` 的最新提交就是目标版本。 |
| 提示哈希不匹配 | 重新下载或构建完整包，排除来自不同版本的 JS 与 WASM 混用。 |
| 本地可用，发布后路径错误 | 核对构建时的 `SITE_BASE`、部署目录和静态入口。服务器应以 `application/wasm` 提供 WASM。 |
| 页面显示旧版本 | 核对 `deploy` 状态与线上清单，刷新页面，在浏览器网络面板检查实际加载的带哈希资源。 |

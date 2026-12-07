// The router, navigation, and static hosting entries share this one catalog.
export const pageCatalog = [
  {
    id: 'home',
    path: '/',
    view: 'HomePage',
    title: 'Picoli · Rust 图片压缩工具',
    description: '基于 Rust 的 JPG、PNG 压缩工具与核心，支持原生 CLI 和 WebAssembly。',
    label: 'Picoli',
    kind: 'project',
  },
  {
    id: 'image',
    path: '/image/',
    view: 'ImagePage',
    title: '图片压缩 · Picoli Web',
    description: '使用 Picoli WebAssembly 压缩 JPG、PNG，默认保留格式，保持尺寸与透明度。',
    label: '图片压缩',
    kind: 'tool',
  },
  {
    id: 'word',
    path: '/word/',
    view: 'WordPage',
    title: 'Word 压缩 · Picoli Web',
    description: '基于 Picoli 压缩 DOCX 内嵌的 JPG、PNG，不重建文档。',
    label: 'Word 压缩',
    kind: 'tool',
  },
] as const;

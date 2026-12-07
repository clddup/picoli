export type ToolKind = 'image' | 'word';
export type ImageFormat = 'JPG' | 'PNG';
export type OutputPolicy = 'preserve' | 'allow-jpeg';

/** Optional metadata keeps older engine adapters and test doubles compatible. */
export interface ImageResult {
  buffer: ArrayBuffer;
  milliseconds: number;
  format?: ImageFormat;
  mime?: 'image/png' | 'image/jpeg';
  extension?: 'png' | 'jpg';
  converted?: boolean;
}
export type QueueStatus = 'inspecting' | 'ready' | 'running' | 'done' | 'cancelled' | 'error';

export interface DocumentStats {
  total: number;
  processed: number;
  compressed: number;
  skipped: number;
  unchanged: number;
  converted?: number;
}

export interface DocumentProgress extends DocumentStats {
  phase: string;
  currentName: string;
}

/** File/Blob/archive values stay raw: queue metadata is invalidated explicitly. */
export interface QueueItem {
  id: string;
  file: File;
  status: QueueStatus;
  error: string;
  removed?: boolean;
  /** Source metadata never changes when an output format is selected. */
  format?: ImageFormat;
  mime?: string;
  extension?: string;
  resultFormat?: ImageFormat;
  resultMime?: string;
  resultExtension?: string;
  converted?: boolean;
  dimensions?: { width: number; height: number };
  sourceUrl?: string;
  resultUrl?: string;
  previewFailed?: boolean;
  blob?: Blob;
  phase?: string;
  milliseconds?: number;
  usedStrength?: number;
  usedOutputPolicy?: OutputPolicy;
  usedEnhanced?: boolean;
  archive?: object;
  imageCount?: number;
  otherMediaCount?: number;
  stats?: DocumentStats;
  progress?: DocumentProgress;
  warnings?: string[];
}

export function documentPhase(progress?: DocumentProgress): string {
  return (
    (
      {
        reading: '读取内嵌图片',
        compressing: '压缩图片',
        packing: '原位替换并打包',
        'long-running': '大图处理中，可随时停止',
        done: '处理完成',
      } as Record<string, string>
    )[progress?.phase ?? ''] ?? '准备文档'
  );
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

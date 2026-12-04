export type ToolKind = 'image' | 'word';
export type QueueStatus = 'inspecting' | 'ready' | 'running' | 'done' | 'cancelled' | 'error';

export interface DocumentStats {
  total: number;
  processed: number;
  compressed: number;
  skipped: number;
  unchanged: number;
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
  format?: 'JPG' | 'PNG';
  mime?: string;
  extension?: string;
  dimensions?: { width: number; height: number };
  sourceUrl?: string;
  resultUrl?: string;
  previewFailed?: boolean;
  blob?: Blob;
  phase?: string;
  milliseconds?: number;
  usedStrength?: number;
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

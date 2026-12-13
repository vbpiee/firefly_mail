import { useEffect, useMemo, useState } from 'react';

export type Attachment = {
  filename: string;
  mime_type: string;
  size_bytes: number;
  data_b64: string;
};

type PreviewKind = 'image' | 'audio' | 'video' | 'text' | 'other';

const ALLOWED_IMAGE_MIMES = new Set(['image/jpeg', 'image/png', 'image/webp']);
const ALLOWED_AUDIO_MIMES = new Set(['audio/mpeg', 'audio/ogg', 'audio/wav', 'audio/mp4']);
const ALLOWED_VIDEO_MIMES = new Set(['video/mp4', 'video/webm']);
const ALLOWED_TEXT_MIMES = new Set(['text/plain', 'text/markdown']);

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${bytes} B`;
}

function classifyMime(mimeType: string): PreviewKind {
  const normalized = (mimeType || '').trim().toLowerCase();
  if (ALLOWED_IMAGE_MIMES.has(normalized)) return 'image';
  if (ALLOWED_AUDIO_MIMES.has(normalized)) return 'audio';
  if (ALLOWED_VIDEO_MIMES.has(normalized)) return 'video';
  if (ALLOWED_TEXT_MIMES.has(normalized)) return 'text';
  return 'other';
}

function decodeBase64Bytes(b64Url: string): Uint8Array {
  let b64 = b64Url.replace(/-/g, '+').replace(/_/g, '/');
  const rem = b64.length % 4;
  if (rem) b64 += '='.repeat(4 - rem);
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

type PreparedAttachment = {
  item: Attachment;
  kind: PreviewKind;
  blobUrl: string;
  textContent: string | null;
};

export default function AttachmentPreview({ attachments }: { attachments: Attachment[] }) {
  const [activeVideoIdx, setActiveVideoIdx] = useState<number | null>(null);
  const [activeImageIdx, setActiveImageIdx] = useState<number | null>(null);
  const [expandedText, setExpandedText] = useState<Record<number, boolean>>({});

  const prepared = useMemo<PreparedAttachment[]>(() => {
    return attachments.map(item => {
      const kind = classifyMime(item.mime_type);
      try {
        const bytes = decodeBase64Bytes(item.data_b64);
        const safeType = kind === 'other' ? 'application/octet-stream' : item.mime_type;
        const blobUrl = URL.createObjectURL(new Blob([bytes as Uint8Array<ArrayBuffer>], { type: safeType }));
        let textContent: string | null = null;
        if (kind === 'text' && bytes.byteLength <= 256 * 1024) {
          textContent = new TextDecoder('utf-8', { fatal: false }).decode(bytes);
        }
        return { item, kind, blobUrl, textContent };
      } catch {
        const fallbackHref =
          'data:application/octet-stream;base64,' +
          item.data_b64.replace(/-/g, '+').replace(/_/g, '/');
        return { item, kind: 'other', blobUrl: fallbackHref, textContent: null };
      }
    });
  }, [attachments]);

  useEffect(() => {
    setActiveVideoIdx(null);
    setActiveImageIdx(null);
    setExpandedText({});
    return () => {
      for (const entry of prepared) {
        if (entry.blobUrl.startsWith('blob:')) {
          URL.revokeObjectURL(entry.blobUrl);
        }
      }
    };
  }, [prepared]);

  useEffect(() => {
    if (activeVideoIdx === null && activeImageIdx === null) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setActiveVideoIdx(null);
        setActiveImageIdx(null);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [activeVideoIdx, activeImageIdx]);

  if (!attachments.length) return null;

  const activeVideo = activeVideoIdx !== null ? prepared[activeVideoIdx] : null;
  const activeImage = activeImageIdx !== null ? prepared[activeImageIdx] : null;

  return (
    <div className="attachments-section">
      <strong className="muted" style={{ fontSize: '0.88rem' }}>
        附件（{attachments.length}）
      </strong>

      <div className="attachment-preview-grid">
        {prepared.map((entry, idx) => {
          const { item, kind, blobUrl, textContent } = entry;
          const sizeLabel = formatBytes(item.size_bytes);

          if (kind === 'image') {
            return (
              <div key={`${item.filename}-${idx}`} className="attach-media-card attach-image-card">
                <button
                  type="button"
                  className="attach-thumb-btn"
                  title="点击放大查看图片"
                  onClick={() => setActiveImageIdx(idx)}
                >
                  <img src={blobUrl} alt={item.filename} className="attach-thumb" />
                </button>
                <div className="attach-meta-row">
                  <div className="attach-name-wrap">
                    <strong className="ellipsis">{item.filename}</strong>
                    <small className="muted">{sizeLabel}</small>
                  </div>
                  <div className="attach-actions">
                    <button type="button" className="soft-btn attach-action-btn" onClick={() => setActiveImageIdx(idx)}>
                      查看大图
                    </button>
                    <a className="secondary attach-action-btn" download={item.filename} href={blobUrl}>
                      保存
                    </a>
                  </div>
                </div>
              </div>
            );
          }

          if (kind === 'audio') {
            return (
              <div key={`${item.filename}-${idx}`} className="attach-media-card attach-audio-card">
                <div className="attach-meta-row">
                  <div className="attach-name-wrap">
                    <strong className="ellipsis">🎵 {item.filename}</strong>
                    <small className="muted">{sizeLabel} · 音频预览</small>
                  </div>
                  <a className="secondary attach-action-btn" download={item.filename} href={blobUrl}>
                    保存
                  </a>
                </div>
                <audio controls preload="metadata" src={blobUrl} className="attach-audio-player" />
              </div>
            );
          }

          if (kind === 'video') {
            return (
              <div key={`${item.filename}-${idx}`} className="attach-media-card attach-video-card">
                <div className="attach-meta-row">
                  <div className="attach-name-wrap">
                    <strong className="ellipsis">🎬 {item.filename}</strong>
                    <small className="muted">{sizeLabel} · 视频附件（点击弹窗播放）</small>
                  </div>
                  <div className="attach-actions">
                    <button
                      type="button"
                      className="primary attach-action-btn"
                      onClick={() => setActiveVideoIdx(idx)}
                    >
                      ▶ 播放视频
                    </button>
                    <a className="secondary attach-action-btn" download={item.filename} href={blobUrl}>
                      保存
                    </a>
                  </div>
                </div>
              </div>
            );
          }

          if (kind === 'text' && textContent !== null) {
            const isOpen = Boolean(expandedText[idx]);
            return (
              <div key={`${item.filename}-${idx}`} className="attach-media-card attach-text-card">
                <div className="attach-meta-row">
                  <div className="attach-name-wrap">
                    <strong className="ellipsis">📝 {item.filename}</strong>
                    <small className="muted">{sizeLabel} · 纯文本附件</small>
                  </div>
                  <div className="attach-actions">
                    <button
                      type="button"
                      className="soft-btn attach-action-btn"
                      onClick={() => setExpandedText(old => ({ ...old, [idx]: !old[idx] }))}
                    >
                      {isOpen ? '收起预览' : '预览文本'}
                    </button>
                    <a className="secondary attach-action-btn" download={item.filename} href={blobUrl}>
                      保存
                    </a>
                  </div>
                </div>
                {isOpen && <pre className="text-attach-preview">{textContent}</pre>}
              </div>
            );
          }

          return (
            <a
              key={`${item.filename}-${idx}`}
              className="attachment-card"
              download={item.filename}
              href={blobUrl}
            >
              <span>📄</span>
              <span>
                <strong style={{ display: 'block', fontSize: '0.92rem' }}>{item.filename}</strong>
                <small className="muted">{sizeLabel} · 点击保存</small>
              </span>
            </a>
          );
        })}
      </div>

      {activeVideo && (
        <div
          className="overlay"
          onClick={e => {
            if (e.target === e.currentTarget) setActiveVideoIdx(null);
          }}
        >
          <section className="card modal-video" role="dialog" aria-modal="true" aria-labelledby="video-modal-title">
            <div className="modal-head">
              <h3 id="video-modal-title" className="ellipsis">🎬 {activeVideo.item.filename}</h3>
              <button
                type="button"
                className="icon-close"
                aria-label="关闭视频播放"
                onClick={() => setActiveVideoIdx(null)}
              >
                ✕
              </button>
            </div>
            <video controls autoPlay playsInline src={activeVideo.blobUrl} className="modal-video-player" />
            <div className="modal-actions">
              <a className="soft-btn" download={activeVideo.item.filename} href={activeVideo.blobUrl}>
                下载视频 ({formatBytes(activeVideo.item.size_bytes)})
              </a>
              <button type="button" className="primary" onClick={() => setActiveVideoIdx(null)}>
                关闭
              </button>
            </div>
          </section>
        </div>
      )}

      {activeImage && (
        <div
          className="overlay"
          onClick={e => {
            if (e.target === e.currentTarget) setActiveImageIdx(null);
          }}
        >
          <section className="card modal-video" role="dialog" aria-modal="true" aria-labelledby="image-modal-title">
            <div className="modal-head">
              <h3 id="image-modal-title" className="ellipsis">🖼️ {activeImage.item.filename}</h3>
              <button
                type="button"
                className="icon-close"
                aria-label="关闭图片预览"
                onClick={() => setActiveImageIdx(null)}
              >
                ✕
              </button>
            </div>
            <div className="modal-image-wrap">
              <img src={activeImage.blobUrl} alt={activeImage.item.filename} className="modal-image-view" />
            </div>
            <div className="modal-actions">
              <a className="soft-btn" download={activeImage.item.filename} href={activeImage.blobUrl}>
                保存图片 ({formatBytes(activeImage.item.size_bytes)})
              </a>
              <button type="button" className="primary" onClick={() => setActiveImageIdx(null)}>
                关闭
              </button>
            </div>
          </section>
        </div>
      )}
    </div>
  );
}

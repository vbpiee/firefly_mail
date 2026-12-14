import { useEffect, useMemo, useRef, useState } from 'react';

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

export function formatMiB(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0.00 MiB';
  const mib = bytes / (1024 * 1024);
  if (mib < 0.01) return '< 0.01 MiB';
  return `${mib.toFixed(2)} MiB`;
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
  const [videoFullscreen, setVideoFullscreen] = useState(false);

  const [activeImageIdx, setActiveImageIdx] = useState<number | null>(null);
  const [imageFullscreen, setImageFullscreen] = useState(false);
  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [naturalScale, setNaturalScale] = useState(1);
  const dragRef = useRef<{ startX: number; startY: number; origX: number; origY: number } | null>(null);
  const [dragging, setDragging] = useState(false);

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
    setVideoFullscreen(false);
    setActiveImageIdx(null);
    setImageFullscreen(false);
    setZoom(1);
    setPan({ x: 0, y: 0 });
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
    setZoom(1);
    setPan({ x: 0, y: 0 });
    setImageFullscreen(false);
    setNaturalScale(1);
  }, [activeImageIdx]);

  useEffect(() => {
    setVideoFullscreen(false);
  }, [activeVideoIdx]);

  useEffect(() => {
    if (activeVideoIdx === null && activeImageIdx === null) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (imageFullscreen) setImageFullscreen(false);
        else if (videoFullscreen) setVideoFullscreen(false);
        else {
          setActiveVideoIdx(null);
          setActiveImageIdx(null);
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [activeVideoIdx, activeImageIdx, imageFullscreen, videoFullscreen]);

  if (!attachments.length) return null;

  const activeVideo = activeVideoIdx !== null ? prepared[activeVideoIdx] : null;
  const activeImage = activeImageIdx !== null ? prepared[activeImageIdx] : null;

  function adjustZoom(nextZoom: number) {
    const clamped = Math.min(4, Math.max(0.25, Math.round(nextZoom * 100) / 100));
    setZoom(clamped);
    if (clamped <= 1) setPan({ x: 0, y: 0 });
  }

  return (
    <div className="attachments-section">
      <strong className="muted" style={{ fontSize: '0.88rem' }}>
        附件（{attachments.length}）
      </strong>

      <div className="attachment-preview-grid">
        {prepared.map((entry, idx) => {
          const { item, kind, blobUrl, textContent } = entry;
          const sizeLabel = formatMiB(item.size_bytes);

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
          <section
            className={`card modal-video ${videoFullscreen ? 'modal-fullscreen' : ''}`}
            role="dialog"
            aria-modal="true"
            aria-labelledby="video-modal-title"
          >
            <div className="modal-head">
              <h3 id="video-modal-title" className="ellipsis">🎬 {activeVideo.item.filename}</h3>
              <div className="viewer-toolbar">
                <button
                  type="button"
                  className="secondary attach-action-btn"
                  data-label={videoFullscreen ? '退出全屏' : '⛶ 全屏'}
                  onClick={() => setVideoFullscreen(v => !v)}
                >
                  {videoFullscreen ? '退出全屏' : '⛶ 全屏'}
                </button>
                <button
                  type="button"
                  className="icon-close"
                  aria-label="关闭视频播放"
                  onClick={() => setActiveVideoIdx(null)}
                >
                  ✕
                </button>
              </div>
            </div>
            <div className="modal-media-body">
              <video controls autoPlay playsInline src={activeVideo.blobUrl} className="modal-video-player" />
            </div>
            <div className="modal-actions">
              <a className="soft-btn" download={activeVideo.item.filename} href={activeVideo.blobUrl}>
                下载视频 ({formatMiB(activeVideo.item.size_bytes)})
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
          <section
            className={`card modal-video ${imageFullscreen ? 'modal-fullscreen' : ''}`}
            role="dialog"
            aria-modal="true"
            aria-labelledby="image-modal-title"
          >
            <div className="modal-head">
              <h3 id="image-modal-title" className="ellipsis">🖼️ {activeImage.item.filename}</h3>
              <div className="viewer-toolbar">
                <button
                  type="button"
                  className="secondary attach-action-btn"
                  data-label="缩小图片"
                  aria-label="缩小图片"
                  onClick={() => adjustZoom(zoom - 0.25)}
                >
                  －
                </button>
                <span className="zoom-readout" data-label="图片缩放比例">{Math.round(zoom * 100)}%</span>
                <button
                  type="button"
                  className="secondary attach-action-btn"
                  data-label="放大图片"
                  aria-label="放大图片"
                  onClick={() => adjustZoom(zoom + 0.25)}
                >
                  ＋
                </button>
                <button
                  type="button"
                  className="secondary attach-action-btn"
                  onClick={() => {
                    setZoom(1);
                    setPan({ x: 0, y: 0 });
                  }}
                >
                  适应窗口
                </button>
                <button
                  type="button"
                  className="secondary attach-action-btn"
                  onClick={() => {
                    setZoom(naturalScale);
                    setPan({ x: 0, y: 0 });
                  }}
                >
                  1:1
                </button>
                <button
                  type="button"
                  className="secondary attach-action-btn"
                  data-label={imageFullscreen ? '退出全屏' : '⛶ 全屏'}
                  onClick={() => setImageFullscreen(v => !v)}
                >
                  {imageFullscreen ? '退出全屏' : '⛶ 全屏'}
                </button>
                <button
                  type="button"
                  className="icon-close"
                  aria-label="关闭图片预览"
                  onClick={() => setActiveImageIdx(null)}
                >
                  ✕
                </button>
              </div>
            </div>
            <div
              className={`image-stage ${zoom > 1 ? (dragging ? 'grabbing' : 'grab') : ''}`}
              onWheel={e => {
                e.preventDefault();
                adjustZoom(zoom + (e.deltaY < 0 ? 0.15 : -0.15));
              }}
              onPointerDown={e => {
                if (zoom <= 1) return;
                (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
                dragRef.current = { startX: e.clientX, startY: e.clientY, origX: pan.x, origY: pan.y };
                setDragging(true);
              }}
              onPointerMove={e => {
                if (!dragRef.current) return;
                setPan({
                  x: dragRef.current.origX + (e.clientX - dragRef.current.startX),
                  y: dragRef.current.origY + (e.clientY - dragRef.current.startY),
                });
              }}
              onPointerUp={() => {
                dragRef.current = null;
                setDragging(false);
              }}
              onPointerCancel={() => {
                dragRef.current = null;
                setDragging(false);
              }}
            >
              <img
                src={activeImage.blobUrl}
                alt={activeImage.item.filename}
                draggable={false}
                onLoad={e => {
                  const img = e.currentTarget;
                  if (img.clientWidth > 0 && img.naturalWidth > 0) {
                    const ratio = img.naturalWidth / img.clientWidth;
                    setNaturalScale(Math.min(4, Math.max(1, Math.round(ratio * 100) / 100)));
                  }
                }}
                style={{
                  transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})`,
                }}
                className="modal-image-view"
              />
            </div>
            <div className="modal-actions">
              <span className="muted" style={{ fontSize: '0.82rem', marginRight: 'auto' }}>
                支持滚轮缩放，放大后可鼠标拖动查看细节
              </span>
              <a className="soft-btn" download={activeImage.item.filename} href={activeImage.blobUrl}>
                保存图片 ({formatMiB(activeImage.item.size_bytes)})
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

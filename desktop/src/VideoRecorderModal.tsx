import { useEffect, useRef, useState } from 'react';
import { formatMiB } from './AttachmentPreview';

type PresetId = 'long' | 'standard' | 'hd';

type Preset = {
  id: PresetId;
  title: string;
  desc: string;
  width: number;
  height: number;
  fps: number;
  videoBps: number;
  audioBps: number;
};

const PRESETS: Preset[] = [
  {
    id: 'long',
    title: '长时留言 · 480p',
    desc: '约 400 kbps，单封满额可录约 4 分 50 秒',
    width: 640,
    height: 480,
    fps: 15,
    videoBps: 350_000,
    audioBps: 48_000,
  },
  {
    id: 'standard',
    title: '标准清晰 · 480p（推荐）',
    desc: '约 720 kbps，单封满额可录约 2 分 40 秒',
    width: 854,
    height: 480,
    fps: 24,
    videoBps: 650_000,
    audioBps: 64_000,
  },
  {
    id: 'hd',
    title: '高清细节 · 720p',
    desc: '约 1.4 Mbps，单封满额可录约 1 分 20 秒',
    width: 1280,
    height: 720,
    fps: 24,
    videoBps: 1_300_000,
    audioBps: 64_000,
  },
];

function pickSupportedMime(): { mimeType: string; ext: 'mp4' | 'webm'; canonicalMime: string } | null {
  if (typeof MediaRecorder === 'undefined') return null;
  const candidates: [string, 'mp4' | 'webm', string][] = [
    ['video/mp4;codecs=avc1.42E01E,mp4a.40.2', 'mp4', 'video/mp4'],
    ['video/mp4;codecs=h264,aac', 'mp4', 'video/mp4'],
    ['video/mp4', 'mp4', 'video/mp4'],
    ['video/webm;codecs=vp8,opus', 'webm', 'video/webm'],
    ['video/webm', 'webm', 'video/webm'],
  ];
  for (const [mimeType, ext, canonicalMime] of candidates) {
    if (MediaRecorder.isTypeSupported(mimeType)) {
      return { mimeType, ext, canonicalMime };
    }
  }
  return null;
}

function formatDuration(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  const mm = String(Math.floor(s / 60)).padStart(2, '0');
  const ss = String(s % 60).padStart(2, '0');
  return `${mm}:${ss}`;
}

export default function VideoRecorderModal({
  open,
  maxRawBytes,
  onClose,
  onAttach,
}: {
  open: boolean;
  maxRawBytes: number;
  onClose: () => void;
  onAttach: (file: File) => void;
}) {
  const [presetId, setPresetId] = useState<PresetId>('standard');
  const [status, setStatus] = useState<'idle' | 'recording' | 'preview'>('idle');
  const [error, setError] = useState('');
  const [elapsed, setElapsed] = useState(0);
  const [recordedBytes, setRecordedBytes] = useState(0);
  const [recordedUrl, setRecordedUrl] = useState('');
  const [recordedBlob, setRecordedBlob] = useState<Blob | null>(null);
  const [recordedExt, setRecordedExt] = useState<'mp4' | 'webm'>('mp4');
  const [recordedMime, setRecordedMime] = useState('video/mp4');

  const liveVideoRef = useRef<HTMLVideoElement | null>(null);
  const streamRef = useRef<MediaStream | null>(null);
  const recorderRef = useRef<MediaRecorder | null>(null);
  const chunksRef = useRef<Blob[]>([]);
  const timerRef = useRef<number | null>(null);

  const preset = PRESETS.find(p => p.id === presetId) || PRESETS[1];
  const safeMaxBytes = Math.max(0, maxRawBytes - 300 * 1024);
  const totalBps = preset.videoBps + preset.audioBps;
  const estMaxSecs = safeMaxBytes > 0 ? Math.floor((safeMaxBytes * 8) / totalBps) : 0;

  function stopStream() {
    if (streamRef.current) {
      for (const track of streamRef.current.getTracks()) {
        track.stop();
      }
      streamRef.current = null;
    }
  }

  function clearTimer() {
    if (timerRef.current !== null) {
      window.clearInterval(timerRef.current);
      timerRef.current = null;
    }
  }

  function clearPreviewUrl(url: string) {
    if (url.startsWith('blob:')) URL.revokeObjectURL(url);
  }

  async function initCamera(targetPreset: Preset) {
    setError('');
    stopStream();
    if (!navigator.mediaDevices?.getUserMedia) {
      setError('当前桌面环境不支持调用摄像头与麦克风');
      return;
    }
    try {
      const stream = await navigator.mediaDevices.getUserMedia({
        video: {
          width: { ideal: targetPreset.width },
          height: { ideal: targetPreset.height },
          frameRate: { ideal: targetPreset.fps },
        },
        audio: true,
      });
      streamRef.current = stream;
      if (liveVideoRef.current) {
        liveVideoRef.current.srcObject = stream;
      }
    } catch (e) {
      setError(`无法访问摄像头或麦克风：${String(e)}`);
    }
  }

  useEffect(() => {
    if (!open) {
      clearTimer();
      recorderRef.current = null;
      stopStream();
      setStatus('idle');
      setElapsed(0);
      setRecordedBytes(0);
      setRecordedBlob(null);
      setRecordedUrl(old => {
        clearPreviewUrl(old);
        return '';
      });
      return;
    }
    if (status === 'idle') {
      initCamera(preset);
    }
    return () => {
      clearTimer();
      stopStream();
    };
  }, [open, presetId]);

  useEffect(() => {
    return () => {
      clearTimer();
      stopStream();
    };
  }, []);

  if (!open) return null;

  function startRecording() {
    setError('');
    if (safeMaxBytes < 64 * 1024) {
      setError('当前邮件剩余空间过小，无法继续录制视频，请先移除部分附件');
      return;
    }
    const stream = streamRef.current;
    if (!stream) {
      setError('摄像头尚未就绪，请检查系统摄像头与麦克风权限');
      return;
    }
    const picked = pickSupportedMime();
    if (!picked) {
      setError('当前系统运行环境不支持浏览器视频编码录制');
      return;
    }
    try {
      chunksRef.current = [];
      let totalSize = 0;
      const recorder = new MediaRecorder(stream, {
        mimeType: picked.mimeType,
        videoBitsPerSecond: preset.videoBps,
        audioBitsPerSecond: preset.audioBps,
      });
      recorder.ondataavailable = ev => {
        if (ev.data && ev.data.size > 0) {
          chunksRef.current.push(ev.data);
          totalSize += ev.data.size;
          setRecordedBytes(totalSize);
          if (totalSize >= safeMaxBytes && recorder.state === 'recording') {
            recorder.stop();
          }
        }
      };
      recorder.onstop = () => {
        clearTimer();
        stopStream();
        const blob = new Blob(chunksRef.current, { type: picked.canonicalMime });
        const url = URL.createObjectURL(blob);
        setRecordedBytes(blob.size);
        setRecordedBlob(blob);
        setRecordedExt(picked.ext);
        setRecordedMime(picked.canonicalMime);
        setRecordedUrl(old => {
          clearPreviewUrl(old);
          return url;
        });
        setStatus('preview');
      };
      recorderRef.current = recorder;
      setElapsed(0);
      setRecordedBytes(0);
      setStatus('recording');
      recorder.start(1000);
      const startedAt = Date.now();
      timerRef.current = window.setInterval(() => {
        setElapsed(Math.floor((Date.now() - startedAt) / 1000));
      }, 500);
    } catch (e) {
      setError(`启动录制失败：${String(e)}`);
    }
  }

  function stopRecording() {
    clearTimer();
    const rec = recorderRef.current;
    if (rec && rec.state === 'recording') {
      rec.stop();
    }
  }

  function retake() {
    setRecordedBlob(null);
    setRecordedUrl(old => {
      clearPreviewUrl(old);
      return '';
    });
    setElapsed(0);
    setRecordedBytes(0);
    setStatus('idle');
    initCamera(preset);
  }

  function attachRecorded() {
    if (!recordedBlob) return;
    const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
    const file = new File([recordedBlob], `video_${stamp}.${recordedExt}`, {
      type: recordedMime,
    });
    onAttach(file);
    onClose();
  }

  return (
    <div
      className="overlay"
      onClick={e => {
        if (e.target === e.currentTarget && status !== 'recording') onClose();
      }}
    >
      <section className="card modal-video" role="dialog" aria-modal="true" aria-labelledby="recorder-title">
        <div className="modal-head">
          <h3 id="recorder-title">🎥 录制加密视频附件</h3>
          <button
            type="button"
            className="icon-close"
            disabled={status === 'recording'}
            aria-label="关闭录制"
            onClick={onClose}
          >
            ✕
          </button>
        </div>

        <div className="recorder-presets">
          {PRESETS.map(p => (
            <button
              key={p.id}
              type="button"
              disabled={status !== 'idle'}
              className={`pref-card ${presetId === p.id ? 'active' : ''}`}
              onClick={() => setPresetId(p.id)}
            >
              <strong>{p.title}</strong>
              <span className="muted" style={{ fontSize: '0.8rem' }}>{p.desc}</span>
            </button>
          ))}
        </div>

        <div className="recorder-stats">
          <span>
            当前可用视频额度：<b>{formatMiB(safeMaxBytes)}</b>（预计最长约 <b>{formatDuration(estMaxSecs)}</b>）
          </span>
          <span>
            已录制：<b>{formatMiB(recordedBytes)}</b> · 时长 <b>{formatDuration(elapsed)}</b>
          </span>
        </div>

        <div className="recorder-stage">
          {status === 'preview' && recordedUrl ? (
            <video controls playsInline src={recordedUrl} className="recorder-preview" />
          ) : (
            <video ref={liveVideoRef} muted autoPlay playsInline className="recorder-preview" />
          )}
          {status === 'recording' && (
            <div className="rec-indicator">● 正在录制 {formatDuration(elapsed)}</div>
          )}
        </div>

        {error && (
          <p className="error" role="alert" style={{ marginTop: 10 }}>
            {error}
          </p>
        )}

        <div className="modal-actions">
          {status === 'idle' && (
            <>
              <button type="button" className="secondary" onClick={onClose}>
                取消
              </button>
              <button
                type="button"
                className="primary"
                disabled={safeMaxBytes < 64 * 1024}
                onClick={startRecording}
              >
                开始录制
              </button>
            </>
          )}
          {status === 'recording' && (
            <button type="button" className="danger" onClick={stopRecording}>
              停止录制
            </button>
          )}
          {status === 'preview' && (
            <>
              <button type="button" className="secondary" onClick={retake}>
                重新录制
              </button>
              <button type="button" className="primary" onClick={attachRecorded}>
                添加到附件（{formatMiB(recordedBytes)}）
              </button>
            </>
          )}
        </div>
      </section>
    </div>
  );
}

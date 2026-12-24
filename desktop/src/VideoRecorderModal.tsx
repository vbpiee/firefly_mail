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

type DeviceChoice = {
  deviceId: string;
  label: string;
};

type MicStatus = 'checking' | 'active' | 'quiet' | 'muted' | 'missing';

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
    ['video/webm;codecs=vp9,opus', 'webm', 'video/webm'],
    ['video/webm', 'webm', 'video/webm'],
  ];
  if (typeof MediaRecorder.isTypeSupported !== 'function') {
    return { mimeType: 'video/webm', ext: 'webm', canonicalMime: 'video/webm' };
  }
  for (const [mimeType, ext, canonicalMime] of candidates) {
    if (MediaRecorder.isTypeSupported(mimeType)) {
      return { mimeType, ext, canonicalMime };
    }
  }
  return null;
}

async function detectContainerFromBlob(blob: Blob, hintMime: string): Promise<{
  playbackMime: string;
  ext: 'mp4' | 'webm';
  canonicalMime: 'video/mp4' | 'video/webm';
}> {
  const lower = hintMime.toLowerCase();
  if (lower.includes('mp4')) {
    return { playbackMime: hintMime || 'video/mp4', ext: 'mp4', canonicalMime: 'video/mp4' };
  }
  if (lower.includes('webm')) {
    return { playbackMime: hintMime || 'video/webm', ext: 'webm', canonicalMime: 'video/webm' };
  }
  try {
    const head = new Uint8Array(await blob.slice(0, 12).arrayBuffer());
    if (head.length >= 8 && head[4] === 0x66 && head[5] === 0x74 && head[6] === 0x79 && head[7] === 0x70) {
      return { playbackMime: 'video/mp4', ext: 'mp4', canonicalMime: 'video/mp4' };
    }
    if (head.length >= 4 && head[0] === 0x1a && head[1] === 0x45 && head[2] === 0xdf && head[3] === 0xa3) {
      return { playbackMime: 'video/webm', ext: 'webm', canonicalMime: 'video/webm' };
    }
  } catch {
    // Ignore sniffing failure and fall back to mp4.
  }
  return { playbackMime: 'video/mp4', ext: 'mp4', canonicalMime: 'video/mp4' };
}

function pickSupportedAudioMime(): {
  mimeType: string;
  ext: 'm4a' | 'ogg' | 'webm';
  canonicalMime: 'audio/mp4' | 'audio/ogg' | 'video/webm';
} | null {
  if (typeof MediaRecorder === 'undefined') return null;
  const candidates: [string, 'm4a' | 'ogg' | 'webm', 'audio/mp4' | 'audio/ogg' | 'video/webm'][] = [
    ['audio/mp4;codecs=mp4a.40.2', 'm4a', 'audio/mp4'],
    ['audio/mp4', 'm4a', 'audio/mp4'],
    ['audio/ogg;codecs=opus', 'ogg', 'audio/ogg'],
    ['audio/ogg', 'ogg', 'audio/ogg'],
    ['audio/webm;codecs=opus', 'webm', 'video/webm'],
    ['audio/webm', 'webm', 'video/webm'],
  ];
  if (typeof MediaRecorder.isTypeSupported !== 'function') {
    return { mimeType: 'audio/webm', ext: 'webm', canonicalMime: 'video/webm' };
  }
  for (const [mimeType, ext, canonicalMime] of candidates) {
    if (MediaRecorder.isTypeSupported(mimeType)) {
      return { mimeType, ext, canonicalMime };
    }
  }
  return null;
}

async function detectAudioContainerFromBlob(blob: Blob, hintMime: string): Promise<{
  playbackMime: string;
  ext: 'm4a' | 'ogg' | 'webm';
  canonicalMime: 'audio/mp4' | 'audio/ogg' | 'video/webm';
}> {
  try {
    const head = new Uint8Array(await blob.slice(0, 12).arrayBuffer());
    if (head.length >= 8 && head[4] === 0x66 && head[5] === 0x74 && head[6] === 0x79 && head[7] === 0x70) {
      return { playbackMime: 'audio/mp4', ext: 'm4a', canonicalMime: 'audio/mp4' };
    }
    if (head.length >= 4 && head[0] === 0x4f && head[1] === 0x67 && head[2] === 0x67 && head[3] === 0x53) {
      return { playbackMime: 'audio/ogg', ext: 'ogg', canonicalMime: 'audio/ogg' };
    }
    if (head.length >= 4 && head[0] === 0x1a && head[1] === 0x45 && head[2] === 0xdf && head[3] === 0xa3) {
      return { playbackMime: 'audio/webm', ext: 'webm', canonicalMime: 'video/webm' };
    }
  } catch {
    // Ignore sniffing failure and fall back to hint MIME.
  }
  const lower = hintMime.toLowerCase();
  if (lower.includes('ogg')) {
    return { playbackMime: 'audio/ogg', ext: 'ogg', canonicalMime: 'audio/ogg' };
  }
  if (lower.includes('webm')) {
    return { playbackMime: 'audio/webm', ext: 'webm', canonicalMime: 'video/webm' };
  }
  return { playbackMime: 'audio/mp4', ext: 'm4a', canonicalMime: 'audio/mp4' };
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
  const [cameraEnabled, setCameraEnabled] = useState(true);
  const [recordedMode, setRecordedMode] = useState<'video' | 'audio'>('video');
  const [status, setStatus] = useState<'idle' | 'recording' | 'preview'>('idle');
  const [error, setError] = useState('');
  const [elapsed, setElapsed] = useState(0);
  const [recordedBytes, setRecordedBytes] = useState(0);
  const [recordedUrl, setRecordedUrl] = useState('');
  const [recordedBlob, setRecordedBlob] = useState<Blob | null>(null);
  const [recordedExt, setRecordedExt] = useState<'mp4' | 'webm' | 'm4a' | 'ogg'>('mp4');
  const [recordedMime, setRecordedMime] = useState('video/mp4');
  const [recordedHasAudio, setRecordedHasAudio] = useState(true);

  const [cameras, setCameras] = useState<DeviceChoice[]>([]);
  const [mics, setMics] = useState<DeviceChoice[]>([]);
  const [selectedCamId, setSelectedCamId] = useState('');
  const [selectedMicId, setSelectedMicId] = useState('');
  const [micStatus, setMicStatus] = useState<MicStatus>('checking');
  const [micLevel, setMicLevel] = useState(0);
  const [hasAudioTrack, setHasAudioTrack] = useState(false);

  const liveVideoRef = useRef<HTMLVideoElement | null>(null);
  const previewVideoRef = useRef<HTMLVideoElement | null>(null);
  const previewAudioRef = useRef<HTMLAudioElement | null>(null);
  const streamRef = useRef<MediaStream | null>(null);
  const recorderRef = useRef<MediaRecorder | null>(null);
  const chunksRef = useRef<Blob[]>([]);
  const timerRef = useRef<number | null>(null);
  const audioCtxRef = useRef<AudioContext | null>(null);
  const audioSourceNodeRef = useRef<MediaStreamAudioSourceNode | null>(null);
  const audioRecordDestRef = useRef<MediaStreamAudioDestinationNode | null>(null);
  const micTimerRef = useRef<number | null>(null);
  const lastHeardAtRef = useRef<number>(0);
  const initSeqRef = useRef<number>(0);
  const selectedCamIdRef = useRef<string>('');
  const selectedMicIdRef = useRef<string>('');
  const cameraEnabledRef = useRef<boolean>(true);
  const autoAudioFallbackRef = useRef<boolean>(false);

  const preset = PRESETS.find(p => p.id === presetId) || PRESETS[1];
  const safeMaxBytes = Math.max(0, maxRawBytes - 300 * 1024);
  const audioOnlyBps = 64_000;
  const totalBps = cameraEnabled ? preset.videoBps + preset.audioBps : audioOnlyBps;
  const estMaxSecs = safeMaxBytes > 0 ? Math.floor((safeMaxBytes * 8) / totalBps) : 0;

  function stopAudioRecordRelay() {
    if (audioRecordDestRef.current) {
      try {
        audioSourceNodeRef.current?.disconnect(audioRecordDestRef.current);
      } catch {
        // Ignore if already disconnected.
      }
      for (const track of audioRecordDestRef.current.stream.getTracks()) {
        track.stop();
      }
      audioRecordDestRef.current = null;
    }
  }

  function stopMicMonitor() {
    if (micTimerRef.current !== null) {
      window.clearInterval(micTimerRef.current);
      micTimerRef.current = null;
    }
    stopAudioRecordRelay();
    if (audioSourceNodeRef.current) {
      try {
        audioSourceNodeRef.current.disconnect();
      } catch {
        // Ignore if already disconnected.
      }
      audioSourceNodeRef.current = null;
    }
    if (audioCtxRef.current) {
      audioCtxRef.current.close().catch(() => {});
      audioCtxRef.current = null;
    }
    setMicLevel(0);
  }

  function stopStream() {
    stopMicMonitor();
    if (liveVideoRef.current) {
      liveVideoRef.current.srcObject = null;
    }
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

  async function refreshDevices() {
    if (!navigator.mediaDevices?.enumerateDevices) return;
    try {
      const list = await navigator.mediaDevices.enumerateDevices();
      const cams = list
        .filter(d => d.kind === 'videoinput')
        .map((d, i) => ({ deviceId: d.deviceId, label: d.label || `摄像头 ${i + 1}` }));
      const audioInputs = list
        .filter(d => d.kind === 'audioinput')
        .map((d, i) => ({ deviceId: d.deviceId, label: d.label || `麦克风 ${i + 1}` }));
      setCameras(cams);
      setMics(audioInputs);
    } catch {
      // Ignore enumerate failure on restricted environments.
    }
  }

  function startMicMonitor(stream: MediaStream) {
    stopMicMonitor();
    const audioTracks = stream.getAudioTracks();
    if (!audioTracks.length) {
      setHasAudioTrack(false);
      setMicStatus('missing');
      return;
    }
    setHasAudioTrack(true);
    const track = audioTracks[0];
    const checkTrackHealth = () => !track.muted && track.enabled && track.readyState === 'live';
    if (!checkTrackHealth()) {
      setMicStatus('muted');
    } else {
      setMicStatus('checking');
    }
    track.onmute = () => setMicStatus('muted');
    track.onunmute = () => {
      lastHeardAtRef.current = Date.now();
      setMicStatus('checking');
    };
    track.onended = () => setMicStatus('missing');

    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) {
      setMicStatus(checkTrackHealth() ? 'active' : 'muted');
      return;
    }
    try {
      const ctx = new AudioCtx();
      audioCtxRef.current = ctx;
      const source = ctx.createMediaStreamSource(stream);
      audioSourceNodeRef.current = source;
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 256;
      source.connect(analyser);
      const samples = new Uint8Array(analyser.fftSize);
      const startedAt = Date.now();
      lastHeardAtRef.current = 0;

      micTimerRef.current = window.setInterval(() => {
        if (!checkTrackHealth()) {
          setMicLevel(0);
          setMicStatus('muted');
          return;
        }
        analyser.getByteTimeDomainData(samples);
        let sumSq = 0;
        for (let i = 0; i < samples.length; i++) {
          const norm = (samples[i] - 128) / 128;
          sumSq += norm * norm;
        }
        const rms = Math.sqrt(sumSq / samples.length);
        const level = Math.min(100, Math.round(rms * 420));
        setMicLevel(level);
        const now = Date.now();
        if (rms > 0.012) {
          lastHeardAtRef.current = now;
          setMicStatus('active');
        } else if (lastHeardAtRef.current > 0 && now - lastHeardAtRef.current <= 3000) {
          setMicStatus('active');
        } else if (now - startedAt > 2500) {
          setMicStatus('quiet');
        } else {
          setMicStatus('checking');
        }
      }, 100);
    } catch {
      setMicStatus(checkTrackHealth() ? 'active' : 'muted');
    }
  }

  async function initCamera(targetPreset: Preset, camId: string, micId: string, camOn: boolean) {
    const seq = ++initSeqRef.current;
    setError('');
    setMicStatus('checking');
    stopStream();
    if (!navigator.mediaDevices?.getUserMedia) {
      setError('当前桌面环境不支持调用摄像头与麦克风');
      return;
    }

    // Explicitly request an ideal sampleRate so WebKitGTK's GStreamerAudioCaptureSource
    // initializes m_sampleRate instead of leaving it at 0 (which breaks MediaRecorder caps).
    const baseAudio: MediaTrackConstraints = { sampleRate: { ideal: 48000 } };
    const audioWithId: MediaTrackConstraints = micId
      ? { ...baseAudio, deviceId: { exact: micId } }
      : baseAudio;

    let stream: MediaStream | null = null;
    if (!camOn) {
      try {
        stream = await navigator.mediaDevices.getUserMedia({ video: false, audio: audioWithId });
      } catch {
        try {
          stream = await navigator.mediaDevices.getUserMedia({ video: false, audio: baseAudio });
        } catch {
          try {
            stream = await navigator.mediaDevices.getUserMedia({ video: false, audio: true });
          } catch (err) {
            if (seq === initSeqRef.current) {
              setError(`无法访问麦克风：${String(err)}`);
              setMicStatus('missing');
              setHasAudioTrack(false);
              await refreshDevices();
            }
            return;
          }
        }
      }
    } else {
      const baseVideo: MediaTrackConstraints = {
        width: { ideal: targetPreset.width },
        height: { ideal: targetPreset.height },
        frameRate: { ideal: targetPreset.fps },
      };

      const videoWithId: MediaTrackConstraints = camId
        ? { ...baseVideo, deviceId: { exact: camId } }
        : baseVideo;

      try {
        stream = await navigator.mediaDevices.getUserMedia({ video: videoWithId, audio: audioWithId });
      } catch {
        try {
          stream = await navigator.mediaDevices.getUserMedia({ video: baseVideo, audio: baseAudio });
        } catch {
          try {
            stream = await navigator.mediaDevices.getUserMedia({ video: baseVideo, audio: true });
          } catch {
            try {
              stream = await navigator.mediaDevices.getUserMedia({ video: baseVideo, audio: false });
            } catch (err) {
              if (seq === initSeqRef.current) {
                // Auto-fallback to audio-only mode on camera-less machines (e.g. ThinkPad X61s).
                if (!autoAudioFallbackRef.current) {
                  autoAudioFallbackRef.current = true;
                  cameraEnabledRef.current = false;
                  setCameraEnabled(false);
                  return;
                }
                setError(`无法访问摄像头：${String(err)}`);
                setMicStatus('missing');
                await refreshDevices();
              }
              return;
            }
          }
        }
      }
    }

    if (seq !== initSeqRef.current) {
      for (const t of stream.getTracks()) t.stop();
      return;
    }

    streamRef.current = stream;
    if (camOn && liveVideoRef.current) {
      liveVideoRef.current.srcObject = stream;
      liveVideoRef.current.play().catch(() => {});
    }
    const vSettings = stream.getVideoTracks()[0]?.getSettings?.();
    const aSettings = stream.getAudioTracks()[0]?.getSettings?.();
    if (camOn && !camId && vSettings?.deviceId) {
      selectedCamIdRef.current = vSettings.deviceId;
      setSelectedCamId(vSettings.deviceId);
    }
    if (!micId && aSettings?.deviceId) {
      selectedMicIdRef.current = aSettings.deviceId;
      setSelectedMicId(aSettings.deviceId);
    }

    startMicMonitor(stream);
    await refreshDevices();
  }

  useEffect(() => {
    if (!open) {
      initSeqRef.current += 1;
      clearTimer();
      recorderRef.current = null;
      stopStream();
      cameraEnabledRef.current = true;
      autoAudioFallbackRef.current = false;
      setCameraEnabled(true);
      setRecordedMode('video');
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
      initCamera(preset, selectedCamIdRef.current, selectedMicIdRef.current, cameraEnabledRef.current);
    }
    const onDeviceChange = () => {
      refreshDevices();
    };
    navigator.mediaDevices?.addEventListener?.('devicechange', onDeviceChange);
    return () => {
      initSeqRef.current += 1;
      navigator.mediaDevices?.removeEventListener?.('devicechange', onDeviceChange);
      clearTimer();
      stopStream();
    };
  }, [open, presetId, cameraEnabled]);

  useEffect(() => {
    if (status === 'preview' && recordedUrl) {
      if (recordedMode === 'audio') {
        previewAudioRef.current?.load();
      } else {
        previewVideoRef.current?.load();
      }
    }
  }, [status, recordedUrl, recordedMode]);

  useEffect(() => {
    return () => {
      initSeqRef.current += 1;
      clearTimer();
      stopStream();
    };
  }, []);

  if (!open) return null;

  function startRecording() {
    setError('');
    const audioOnly = !cameraEnabledRef.current;
    if (safeMaxBytes < 64 * 1024) {
      setError('当前邮件剩余空间过小，无法继续录制，请先移除部分附件');
      return;
    }
    const stream = streamRef.current;
    if (!stream) {
      setError(audioOnly ? '麦克风尚未就绪，请检查系统麦克风权限' : '摄像头尚未就绪，请检查系统摄像头与麦克风权限');
      return;
    }
    const liveAudioTrack = stream.getAudioTracks().find(t => t.readyState === 'live' && t.enabled);
    const hasAudio = Boolean(liveAudioTrack);
    if (audioOnly && !hasAudio) {
      setError('未检测到可用麦克风，无法仅录制音频');
      return;
    }
    const picked = audioOnly ? pickSupportedAudioMime() : pickSupportedMime();
    try {
      audioCtxRef.current?.resume().catch(() => {});
      stopAudioRecordRelay();
      chunksRef.current = [];
      let totalSize = 0;
      setRecordedHasAudio(hasAudio);
      setRecordedMode(audioOnly ? 'audio' : 'video');

      // Work around WebKitGTK 2.50 GStreamer MediaRecorder bug where a hardware mic track
      // reports sampleRate === 0 and causes encodebin to set invalid restriction caps (rate=0).
      // When sampleRate is 0/missing, relay audio via AudioContext's MediaStreamDestinationNode
      // which always carries a valid non-zero sample rate.
      let recordStream: MediaStream = stream;
      const reportedRate = liveAudioTrack?.getSettings?.().sampleRate ?? 0;
      if (hasAudio && !(reportedRate > 0) && audioCtxRef.current) {
        try {
          const ctx = audioCtxRef.current;
          const srcNode = audioSourceNodeRef.current ?? ctx.createMediaStreamSource(stream);
          audioSourceNodeRef.current = srcNode;
          const dest = ctx.createMediaStreamDestination();
          srcNode.connect(dest);
          audioRecordDestRef.current = dest;
          recordStream = audioOnly
            ? dest.stream
            : new MediaStream([...stream.getVideoTracks(), ...dest.stream.getAudioTracks()]);
        } catch {
          // Fall back to recording raw stream if WebAudio destination is unavailable.
          recordStream = stream;
        }
      }

      const options: MediaRecorderOptions = audioOnly
        ? {
            audioBitsPerSecond: audioOnlyBps,
            ...(picked ? { mimeType: picked.mimeType } : {}),
          }
        : {
            videoBitsPerSecond: preset.videoBps,
            ...(hasAudio ? { audioBitsPerSecond: preset.audioBps } : {}),
            ...(picked ? { mimeType: picked.mimeType } : {}),
          };
      const recorder = new MediaRecorder(recordStream, options);
      recorder.onerror = ev => {
        const msg = (ev as unknown as { error?: { message?: string } })?.error?.message;
        if (msg) setError(`录制异常：${msg}`);
      };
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
      recorder.onstop = async () => {
        clearTimer();
        stopStream();
        if (!chunksRef.current.length) {
          setStatus('idle');
          setError(audioOnly ? '未采集到有效音频数据，请重试' : '未采集到有效视频数据，请重试');
          initCamera(preset, selectedCamIdRef.current, selectedMicIdRef.current, cameraEnabledRef.current);
          return;
        }
        const hintMime = recorder.mimeType || picked?.mimeType || '';
        const rawBlob = new Blob(chunksRef.current, hintMime ? { type: hintMime } : undefined);
        if (rawBlob.size === 0) {
          setStatus('idle');
          setError(audioOnly ? '录制结果为空，请检查麦克风状态后重试' : '录制结果为空，请检查摄像头状态后重试');
          initCamera(preset, selectedCamIdRef.current, selectedMicIdRef.current, cameraEnabledRef.current);
          return;
        }
        const detected = audioOnly
          ? await detectAudioContainerFromBlob(rawBlob, hintMime)
          : await detectContainerFromBlob(rawBlob, hintMime);
        const playbackBlob =
          rawBlob.type === detected.playbackMime
            ? rawBlob
            : new Blob(chunksRef.current, { type: detected.playbackMime });
        const url = URL.createObjectURL(playbackBlob);
        setRecordedBytes(playbackBlob.size);
        setRecordedBlob(playbackBlob);
        setRecordedExt(detected.ext);
        setRecordedMime(detected.canonicalMime);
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
      stopAudioRecordRelay();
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
    initCamera(preset, selectedCamIdRef.current, selectedMicIdRef.current, cameraEnabledRef.current);
  }

  function attachRecorded() {
    if (!recordedBlob) return;
    const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
    const prefix = recordedMode === 'audio' ? 'audio' : 'video';
    const file = new File([recordedBlob], `${prefix}_${stamp}.${recordedExt}`, {
      type: recordedMime,
    });
    onAttach(file);
    onClose();
  }

  const micBanner = (() => {
    if (micStatus === 'missing') {
      return {
        tone: 'danger',
        text: '⚠️ 未检测到可用音频输入设备，本次视频将无声音',
      };
    }
    if (micStatus === 'muted') {
      return {
        tone: 'danger',
        text: '🔇 麦克风已静音或被系统禁用，将无法录到声音',
      };
    }
    if (micStatus === 'active') {
      return {
        tone: 'ok',
        text: '🎤 麦克风收音正常',
      };
    }
    if (micStatus === 'quiet') {
      return {
        tone: status === 'recording' ? 'warn' : 'muted',
        text:
          status === 'recording'
            ? '⚠️ 暂未检测到人声输入，请检查麦克风是否静音或选错设备'
            : '🎤 麦克风已连接 · 请试说几句话测试收音',
      };
    }
    return {
      tone: 'muted',
      text: '🎤 正在检测麦克风收音…',
    };
  })();

  return (
    <div
      className="overlay"
      onClick={e => {
        if (e.target === e.currentTarget && status !== 'recording') onClose();
      }}
    >
      <section className="card modal-video" role="dialog" aria-modal="true" aria-labelledby="recorder-title">
        <div className="modal-head">
          <h3 id="recorder-title">
            {cameraEnabled ? '🎥 录制加密视频 / 音频附件' : '🎙️ 纯音频录制（已关闭摄像头）'}
          </h3>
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

        {status !== 'preview' && (
          <div className="recorder-mode-bar">
            <button
              type="button"
              data-label="切换摄像头"
              disabled={status !== 'idle'}
              className={cameraEnabled ? 'soft-btn' : 'primary'}
              onClick={() => {
                const next = !cameraEnabled;
                cameraEnabledRef.current = next;
                setCameraEnabled(next);
              }}
            >
              {cameraEnabled
                ? '📷 摄像头已开启 · 点击关闭（仅录音频）'
                : '🎙️ 已关闭摄像头（仅录音频） · 点击开启摄像头'}
            </button>
            {!cameraEnabled && (
              <span className="muted" style={{ fontSize: '0.82rem' }}>
                纯音频留言约 64 kbps，体积更小、可录更长时间
              </span>
            )}
          </div>
        )}

        {cameraEnabled && (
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
        )}

        {status !== 'preview' && (
          <div className="recorder-devices">
            <label>
              <span>摄像头设备</span>
              <select
                aria-label="选择摄像头"
                disabled={status !== 'idle' || !cameraEnabled}
                value={cameraEnabled ? selectedCamId : ''}
                onChange={e => {
                  const nextCam = e.target.value;
                  selectedCamIdRef.current = nextCam;
                  setSelectedCamId(nextCam);
                  if (status === 'idle' && cameraEnabledRef.current) {
                    initCamera(preset, nextCam, selectedMicIdRef.current, true);
                  }
                }}
              >
                {!cameraEnabled ? (
                  <option value="">已关闭摄像头（仅录音频）</option>
                ) : (
                  <>
                    {!cameras.length && <option value="">默认摄像头</option>}
                    {cameras.map(c => (
                      <option key={c.deviceId || c.label} value={c.deviceId}>
                        {c.label}
                      </option>
                    ))}
                  </>
                )}
              </select>
            </label>
            <label>
              <span>音频输入设备</span>
              <select
                aria-label="选择音频输入设备"
                disabled={status !== 'idle'}
                value={selectedMicId}
                onChange={e => {
                  const nextMic = e.target.value;
                  selectedMicIdRef.current = nextMic;
                  setSelectedMicId(nextMic);
                  if (status === 'idle') {
                    initCamera(preset, selectedCamIdRef.current, nextMic, cameraEnabledRef.current);
                  }
                }}
              >
                {!mics.length && <option value="">未检测到麦克风</option>}
                {mics.map(m => (
                  <option key={m.deviceId || m.label} value={m.deviceId}>
                    {m.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
        )}

        <div className="recorder-stats">
          <span>
            当前可用{cameraEnabled ? '视频' : '音频'}额度：<b>{formatMiB(safeMaxBytes)}</b>（预计最长约 <b>{formatDuration(estMaxSecs)}</b>）
          </span>
          <span>
            已录制：<b>{formatMiB(recordedBytes)}</b> · 时长 <b>{formatDuration(elapsed)}</b>
          </span>
        </div>

        {status !== 'preview' && (
          <div className={`mic-status-bar mic-${micBanner.tone}`} role="status">
            <span>{micBanner.text}</span>
            {hasAudioTrack && (
              <div className="mic-meter-wrap" aria-label="麦克风收音电平">
                <div className="mic-meter-track">
                  <div className="mic-meter-fill" style={{ width: `${micLevel}%` }} />
                </div>
                <span className="muted" style={{ fontSize: '0.76rem', minWidth: 34, textAlign: 'right' }}>
                  {micLevel}%
                </span>
              </div>
            )}
          </div>
        )}

        {status === 'preview' && (
          <div className={`mic-status-bar mic-${recordedHasAudio ? 'ok' : 'warn'}`} role="status">
            <span>
              {recordedMode === 'audio'
                ? '🎙️ 音频录制完成，请点击下方播放器试听确认'
                : recordedHasAudio
                  ? '🎬 录制完成（含音频轨），请点击下方播放器回看确认画面与声音'
                  : '⚠️ 本次录制未包含音轨，视频无声音'}
            </span>
          </div>
        )}

        <div className={`recorder-stage ${!cameraEnabled || (status === 'preview' && recordedMode === 'audio') ? 'recorder-stage-audio' : ''}`}>
          {status === 'preview' && recordedUrl ? (
            recordedMode === 'audio' ? (
              <div className="recorder-audio-box">
                <div className="recorder-audio-icon" aria-hidden="true">🎙️</div>
                <strong>加密语音留言已就绪</strong>
                <audio
                  key={`recorded-audio-${recordedUrl}`}
                  ref={previewAudioRef}
                  controls
                  preload="auto"
                  src={recordedUrl}
                  className="recorder-audio-player"
                  onError={() => setError('当前浏览器暂不支持预览该音频编码格式，您仍可添加到附件或点击重录')}
                />
              </div>
            ) : (
              <video
                key={`recorded-preview-${recordedUrl}`}
                ref={previewVideoRef}
                controls
                playsInline
                preload="auto"
                src={recordedUrl}
                className="recorder-preview"
                onError={() => setError('当前浏览器暂不支持预览该编码格式，您仍可添加到附件或点击重录')}
              />
            )
          ) : !cameraEnabled ? (
            <div className="recorder-audio-box">
              <div className="recorder-audio-icon" aria-hidden="true">🎙️</div>
              <strong>摄像头已关闭 · 纯音频录制模式</strong>
              <span className="muted" style={{ fontSize: '0.86rem' }}>
                {status === 'recording'
                  ? '正在录制加密语音附件，点击下方「停止录制」结束'
                  : '仅调用麦克风，物理摄像头保持关闭状态'}
              </span>
            </div>
          ) : (
            <video
              key="live-camera"
              ref={liveVideoRef}
              muted
              autoPlay
              playsInline
              className="recorder-preview"
            />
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

import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import {
  ArrowLeft, ArrowRight, ChevronsLeftRight, Crown, GitCompare, Loader2, RotateCcw,
  Undo2, ZoomIn, ZoomOut,
} from "lucide-react";
import type { MediaItem } from "../types";
import {
  DUEL_MODES, FIT, duelStep, limitFraming, zoomAt,
  type Decision, type DuelMode, type DuelSession, type Framing, type Side,
} from "../utils/duel";
import { fileName } from "../utils/proofs";
import type { RawPreview } from "../utils/reviewSession";
import { buildCssTransform, normalizeRotation } from "../utils/transform";
import { CdsButton } from "./CdsButton";
import { CdsDialog } from "./CdsDialog";
import "./DuelView.css";

interface Props {
  context: DuelSession;
  resolvePreviewSrc: (item: MediaItem) => string | null;
  rawEntries: ReadonlyMap<string, RawPreview>;
  onRaw: (path: string, retry: boolean) => void;
  onUse: (winner: MediaItem, action: Decision) => Promise<void>;
  onClose: () => void;
}

function label(item: MediaItem) {
  const status = { pending: "待审", keep: "保留", reject: "去除" }[item.status];
  return [fileName(item), status, item.rating && item.rating + "★", item.jpg_path && item.raw_path && "RAW"].filter(Boolean).join("  ·  ");
}

const modes = Object.keys(DUEL_MODES) as DuelMode[];
interface FrameProps extends Pick<Props, "resolvePreviewSrc" | "rawEntries" | "onRaw"> {
  a: MediaItem;
  b: MediaItem | null;
  mode: DuelMode;
  setMode: (mode: DuelMode) => void;
  choose?: (side: Side) => void;
  canPlay: boolean;
  onReady: (ready: boolean) => void;
}

function Frame({ a, b, mode, setMode, resolvePreviewSrc, rawEntries, onRaw, choose, canPlay, onReady }: FrameProps) {
  const [ratio, setRatio] = useState(50);
  const [framing, setFraming] = useState<Framing>(FIT);
  const [solo, setSolo] = useState<Side | null>(null);
  const [revision, setRevision] = useState(0);
  const [states, setStates] = useState<Partial<Record<Side, "loaded" | "failed">>>({});
  const drag = useRef<{ id: number; x: number; y: number; base: Framing; width: number; height: number;
    align: boolean; wipe: boolean; left: number } | null>(null);
  const canvas = useRef<HTMLDivElement>(null);
  const split = !!b && !solo && mode === "split";
  const wipe = !!b && !solo && mode === "wipe";
  const overlay = !!b && !solo && mode === "overlay";
  const ready = states.A === "loaded" && (!b || states.B === "loaded");
  const failure = (item: MediaItem | null, side: Side) => item && (
    states[side] === "failed" || (!item.jpg_path && (!item.raw_path || rawEntries.get(item.raw_path)?.error))
  );
  const failed = failure(a, "A") ? "A" : failure(b, "B") ? "B" : null;

  useEffect(() => {
    for (const item of [a, b]) if (item && !item.jpg_path && item.raw_path) onRaw(item.raw_path, false);
  }, [a, b, onRaw]);
  useEffect(() => { onReady(ready && !failed); }, [onReady, ready, failed]);

  useEffect(() => {
    const node = canvas.current;
    if (!node) return;
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      const bounds = node.getBoundingClientRect();
      const w = bounds.width / (split ? 2 : 1);
      if (!w || !bounds.height || !e.deltaY) return;
      const x = e.clientX - bounds.left;
      const px = (x - (split && x >= w ? w : 0)) / w - 0.5;
      const py = (e.clientY - bounds.top) / bounds.height - 0.5;
      setFraming(f => zoomAt(f, e.deltaY < 0 ? 1.2 : 1 / 1.2, px, py));
    };
    node.addEventListener("wheel", wheel, { passive: false });
    return () => node.removeEventListener("wheel", wheel);
  }, [split]);

  function changeMode(next: DuelMode) {
    setSolo(null);
    setMode(next);
  }
  useEffect(() => {
    const keydown = (event: KeyboardEvent) => {
      if (!canPlay || event.isComposing || event.defaultPrevented || event.ctrlKey || event.metaKey ||
          event.altKey || event.shiftKey) return;
      if (b && /^[1-4]$/.test(event.key)) {
        event.preventDefault();
        changeMode(modes[Number(event.key) - 1]);
      } else if (event.key === "0") {
        event.preventDefault();
        setFraming(FIT);
        setRatio(50);
        setSolo(null);
      } else if (choose && (event.key === "ArrowLeft" || event.key === "ArrowRight") &&
          !(event.target instanceof HTMLInputElement)) {
        event.preventDefault();
        if (ready && !failed && !event.repeat && !drag.current) choose(event.key === "ArrowLeft" ? "A" : "B");
      }
    };
    window.addEventListener("keydown", keydown);
    return () => window.removeEventListener("keydown", keydown);
  });

  function layer(item: MediaItem, side: Side) {
    const second = side === "B";
    const { x, y, dx, dy, scale } = framing;
    const src = resolvePreviewSrc(item);
    const rot = normalizeRotation(item.rotation);
    const style: CSSProperties = {
      visibility: solo && solo !== side ? "hidden" : undefined,
      opacity: second && overlay ? ratio / 100 : 1,
      clipPath: second && wipe ? `inset(0 0 0 ${ratio}%)` : undefined,
      mixBlendMode: second && !solo && mode === "difference" ? "difference" : "normal",
    };
    return (
      <div className="duel-layer" key={side} style={style} data-duel-side={side}>
        <div className="duel-plane" style={{
          transform: `translate(${100 * (x + (second ? dx * scale : 0))}%, ${100 * (y + (second ? dy * scale : 0))}%) scale(${scale})`,
        }}>
          {src && <img key={revision} draggable={false} src={revision ? src + (src.includes("?") ? "&" : "?") + "retry=" + revision : src}
            alt={side + " " + fileName(item)}
            style={{ width: rot % 180 ? "100cqh" : "100cqw", height: rot % 180 ? "100cqw" : "100cqh",
              transform: buildCssTransform(rot, item.flip_h, item.flip_v) }}
            onLoad={() => setStates(prev => ({ ...prev, [side]: "loaded" }))}
            onError={() => setStates(prev => ({ ...prev, [side]: "failed" }))} />}
        </div>
      </div>
    );
  }

  return <>
    <div className="duel-tools">
      {b && <div className="flex items-center gap-1">
        {modes.map((m, i) => <CdsButton key={m} size="sm" aria-pressed={!solo && mode === m}
          variant={!solo && mode === m ? "primary" : "ghost"} title={DUEL_MODES[m] + " (" + (i + 1) + ")"}
          onClick={() => changeMode(m)}>{DUEL_MODES[m]}</CdsButton>)}
        <span className="h-5 border-l border-[var(--cds-border)] mx-1" />
        {(["A", "B"] as Side[]).map(side => <CdsButton key={side} size="sm" aria-pressed={solo === side}
          variant={solo === side ? "primary" : "ghost"} title="再按一次返回对比"
          onClick={() => setSolo(solo === side ? null : side)}>只看 {side}</CdsButton>)}
      </div>}
      <div className="flex gap-1 items-center">
        <CdsButton size="iconSm" variant="ghost" aria-label="缩小预览" icon={<ZoomOut size={16} />}
          disabled={framing.scale <= 1} onClick={() => setFraming(f => zoomAt(f, 1 / 1.3))} />
        <span className="w-12 text-center tabular-nums">{Math.round(framing.scale * 100)}%</span>
        <CdsButton size="iconSm" variant="ghost" aria-label="放大预览" icon={<ZoomIn size={16} />}
          disabled={framing.scale >= 12} onClick={() => setFraming(f => zoomAt(f, 1.3))} />
        <CdsButton size="sm" variant="ghost" title="复位 (0)" icon={<RotateCcw size={14} />}
          onClick={() => { setFraming(FIT); setRatio(50); setSolo(null); }}>复位</CdsButton>
      </div>
    </div>
    <div className="duel-stage" ref={canvas} data-mode={solo || (b ? mode : "winner")} data-split={split}
      aria-label="照片预览" onPointerDown={e => {
        if (e.button !== 0 || drag.current || !ready || !canPlay) return;
        const { width, height, left } = e.currentTarget.getBoundingClientRect();
        if (!width || !height) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        e.currentTarget.focus({ preventScroll: true });
        drag.current = { id: e.pointerId, x: e.clientX, y: e.clientY, base: framing, width: split ? width / 2 : width,
          height, left, align: !!b && e.altKey,
          wipe: wipe && !e.altKey && (Math.abs((e.clientX - left) - width * ratio / 100) <= 20 || framing.scale === 1) };
      }} tabIndex={-1}
      onLostPointerCapture={e => { if (drag.current?.id === e.pointerId) drag.current = null; }}
      onPointerMove={e => {
        const d = drag.current;
        if (!d || d.id !== e.pointerId) return;
        if (d.wipe) {
          setRatio(Math.round(Math.min(100, Math.max(0, (e.clientX - d.left) * 100 / d.width))));
          return;
        }
        const x = (e.clientX - d.x) / d.width, y = (e.clientY - d.y) / d.height;
        setFraming(limitFraming(d.align ?
          { ...d.base, dx: d.base.dx + x / d.base.scale, dy: d.base.dy + y / d.base.scale } :
          { ...d.base, x: d.base.x + x, y: d.base.y + y }));
      }}>
      {layer(a, "A")}
      {b && layer(b, "B")}
      {wipe && <div className="duel-divider" style={{ left: ratio + "%" }}><ChevronsLeftRight size={19} /></div>}
      {!ready && <div className="absolute inset-0 flex items-center justify-center gap-3 bg-black/60 text-white">
        {failed ? <>
          <span>{failed} 图预览失败，无法继续选择</span>
          <button type="button" className="px-4 py-2 rounded-lg bg-white/20 cursor-pointer" onClick={() => {
            const item = failed === "A" ? a : b;
            if (item && !item.jpg_path && item.raw_path) onRaw(item.raw_path, true);
            setStates({});
            setRevision(v => v + 1);
          }}>重新加载</button>
        </> : <><Loader2 size={16} className="animate-spin" /> 加载预览…</>}
      </div>}
    </div>
    <div className="duel-hint">
      {(wipe || overlay) && <label className="flex gap-2 items-center">
        {wipe ? "分界位置" : "B 不透明度"}
        <input type="range" min="0" max="100" value={ratio} aria-label={wipe ? "分界位置" : "B 不透明度"}
          onChange={e => setRatio(Number(e.target.value))} />
        <span className="tabular-nums w-9">{ratio}%</span>
      </label>}
      {mode === "difference" && b && !solo && <span>屏幕预览差异，越暗越接近</span>}
      <span>滚轮缩放 · 拖动平移{b && " · Alt 拖动对齐 B"}</span>
    </div>
    {b && <div className="duel-choices">
      {([a, b]).map((item, i) => {
        const side = i ? "B" : "A";
        return (
          <div key={side} className={i ? "flex-row-reverse" : ""}>
            {choose ? <CdsButton size="md" variant="secondary" iconPosition={i ? "right" : "left"}
              icon={i ? <ArrowRight size={16} /> : <ArrowLeft size={16} />} disabled={!ready || !!failed || !canPlay}
              onClick={e => { if (e.detail < 2) choose(side); }}>选 {side}</CdsButton> : <strong>{side}</strong>}
            <span className="truncate" title={label(item)}>{label(item)}</span>
          </div>
        );
      })}
    </div>}
  </>;
}

export function DuelView({ context, onClose, onUse, ...preview }: Props) {
  const [choices, setChoices] = useState<Side[]>([]);
  const [mode, setMode] = useState<DuelMode>(context.items.length === 2 ? "wipe" : "split");
  const [ready, setReady] = useState(false);
  const [confirm, setConfirm] = useState<"exit" | "rejectOthers" | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const lock = useRef(false);
  const step = useMemo(() => duelStep(context.items, choices), [context, choices]);
  const { winner } = step;
  const undo = useCallback(() => {
    if (lock.current || !choices.length) return;
    setReady(false);
    setConfirm(null);
    setError("");
    setChoices(prev => prev.slice(0, -1));
  }, [choices.length]);
  useEffect(() => {
    const keydown = (e: KeyboardEvent) => {
      if (e.isComposing || e.defaultPrevented || e.altKey || e.shiftKey) return;
      if ((e.key === "Backspace" || ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z"))) {
        e.preventDefault();
        if (!e.repeat && !confirm) undo();
      }
    };
    window.addEventListener("keydown", keydown);
    return () => window.removeEventListener("keydown", keydown);
  }, [undo, confirm]);

  async function apply(action: Decision) {
    if (lock.current || !winner || !ready || context.readOnly) return;
    if (action === "rejectOthers" && confirm !== "rejectOthers") {
      setConfirm("rejectOthers");
      return;
    }
    lock.current = true;
    setBusy(true);
    setError("");
    try {
      await onUse(winner, action);
    } catch (e) {
      setConfirm(null);
      setError(String(e));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }
  const total = context.items.length;
  const progress = choices.length / (total - 1);
  const subtitle = [
    `${total} 张照片`,
    context.videos ? `跳过 ${context.videos} 个视频` : "",
    context.readOnly ? "固定参考图 · 仅预览" : winner ? "尚未写入标记" :
      `第 ${step.round} 轮 · ${step.pair} / ${step.count} 组${step.bye ? " · 末张轮空" : ""}`,
  ].filter(Boolean).join("  ·  ");
  return (
    <CdsDialog title={context.readOnly ? "双图对比" : winner ? "优选结果" : "逐轮优选"}
      icon={winner ? <Crown size={19} /> : <GitCompare size={19} />}
      subtitle={subtitle} titleId="duel-title" size="stage" closeLabel="退出对比优选"
      preventClose={busy} bodyClassName="!p-0 !overflow-hidden min-h-0 flex flex-col"
      onClose={() => confirm ? setConfirm(null) : choices.length ? setConfirm("exit") : onClose()}
      headerRight={!context.readOnly && <>
        <span className="text-[13px] tabular-nums text-[var(--cds-text-muted)] mr-2">已选 {choices.length} / {total - 1} 次</span>
        <CdsButton variant="secondary" size="sm" icon={<Undo2 size={15} />} title="撤回上一步 (Backspace)"
          disabled={!choices.length || busy || !!confirm} onClick={undo}>撤回上一步</CdsButton>
      </>}>
      {!context.readOnly && <div className="h-0.5 bg-[var(--cds-alpha-1)] shrink-0">
        <div className="h-full bg-[var(--cds-fill-accent)]" style={{ width: progress * 100 + "%" }} />
      </div>}
      <Frame key={choices.length} {...preview} a={step.a} b={step.b} mode={mode} setMode={setMode}
        canPlay={!busy && !confirm} onReady={setReady}
        choose={context.readOnly ? undefined : side => {
          if (winner || busy || confirm) return;
          setReady(false);
          setChoices([...choices, side]);
        }} />
      {error && <div role="alert" className="text-center text-[13px] text-[var(--cds-status-reject)] px-4 pb-2 break-all">{error}</div>}
      {confirm ? (
        <div className="duel-actions" role="alert">
          <span>{confirm === "exit" ? "退出将丢弃本次选择，审片标记不变。" :
            `保留优选，另 ${total - 1} 张标记为去除（含 ${context.items.filter(i => i !== winner && i.status === "keep").length} 张已保留）。文件不会删除。`}</span>
          <CdsButton variant="ghost" disabled={busy} onClick={() => setConfirm(null)}>取消</CdsButton>
          <CdsButton variant="danger" disabled={busy || (confirm === "rejectOthers" && !ready)}
            onClick={e => { if (e.detail < 2) { if (confirm === "exit") onClose(); else void apply("rejectOthers"); } }}>
            {confirm === "exit" ? "放弃并退出" : busy ? "核对文件中…" : "确认标记"}
          </CdsButton>
        </div>
      ) : winner && (
        <div className="duel-actions">
          <span className="truncate flex-1" title={label(winner)}>{busy ? "核对原文件与配对状态…" : label(winner)}</span>
          <CdsButton variant="secondary" disabled={!ready || busy} onClick={() => void apply("select")}>仅选中优选</CdsButton>
          <CdsButton variant="primary" disabled={!ready || busy} onClick={() => void apply("keep")}>标记优选为保留</CdsButton>
          <CdsButton variant="secondary" disabled={!ready || busy} onClick={() => void apply("rejectOthers")}>保留优选，其余标去除…</CdsButton>
        </div>
      )}
    </CdsDialog>
  );
}

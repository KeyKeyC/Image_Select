import { useEffect, useRef, useState } from "react";

interface VerticalPaneResizerProps {
  onDragStart: () => void;
  onDragDelta: (dx: number) => void;
  onDragEnd?: () => void;
  onReset?: () => void;
  title: string;
  ariaLabel: string;
}

export function VerticalPaneResizer({
  onDragStart,
  onDragDelta,
  onDragEnd,
  onReset,
  title,
  ariaLabel,
}: VerticalPaneResizerProps) {
  const [dragging, setDragging] = useState(false);
  const draggingRef = useRef(false);
  const startXRef = useRef(0);
  const pointerIdRef = useRef<number | null>(null);
  const captureElRef = useRef<HTMLDivElement | null>(null);
  const callbacksRef = useRef({ onDragStart, onDragDelta, onDragEnd });
  callbacksRef.current = { onDragStart, onDragDelta, onDragEnd };

  useEffect(() => {
    const handleMove = (e: PointerEvent) => {
      if (!draggingRef.current) return;
      if (pointerIdRef.current !== null && e.pointerId !== pointerIdRef.current) return;
      callbacksRef.current.onDragDelta(e.clientX - startXRef.current);
    };

    const stopDrag = (e?: Event) => {
      if (!draggingRef.current) return;
      if (
        e instanceof PointerEvent &&
        pointerIdRef.current !== null &&
        e.pointerId !== pointerIdRef.current
      ) {
        return;
      }
      const pid = pointerIdRef.current;
      const el = captureElRef.current;
      pointerIdRef.current = null;
      captureElRef.current = null;
      if (el && pid !== null) {
        try {
          if (el.hasPointerCapture?.(pid)) {
            el.releasePointerCapture(pid);
          }
        } catch {}
      }
      draggingRef.current = false;
      setDragging(false);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
      callbacksRef.current.onDragEnd?.();
    };

    window.addEventListener("pointermove", handleMove);
    window.addEventListener("pointerup", stopDrag);
    window.addEventListener("pointercancel", stopDrag);
    window.addEventListener("blur", stopDrag);
    return () => {
      window.removeEventListener("pointermove", handleMove);
      window.removeEventListener("pointerup", stopDrag);
      window.removeEventListener("pointercancel", stopDrag);
      window.removeEventListener("blur", stopDrag);
      if (draggingRef.current) {
        draggingRef.current = false;
        document.body.style.cursor = "";
        document.body.style.userSelect = "";
      }
    };
  }, []);

  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={ariaLabel}
      title={title}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        pointerIdRef.current = e.pointerId;
        captureElRef.current = e.currentTarget;
        try {
          e.currentTarget.setPointerCapture(e.pointerId);
        } catch {}
        startXRef.current = e.clientX;
        draggingRef.current = true;
        setDragging(true);
        document.body.style.cursor = "col-resize";
        document.body.style.userSelect = "none";
        callbacksRef.current.onDragStart();
      }}
      onDoubleClick={(e) => {
        e.preventDefault();
        onReset?.();
      }}
      className="w-[9px] -mx-[4px] shrink-0 h-full cursor-col-resize relative z-20 group select-none flex items-center justify-center touch-none"
    >
      <div
        className={`w-[2px] h-full rounded-full transition-colors ${
          dragging
            ? "bg-[var(--cds-fill-accent)]"
            : "bg-transparent group-hover:bg-[var(--cds-fill-accent)]/70"
        }`}
      />
      <div
        className={`absolute w-[4px] h-10 rounded-full transition-all pointer-events-none ${
          dragging
            ? "bg-[var(--cds-fill-accent)] scale-y-110 opacity-100"
            : "bg-[var(--cds-alpha-4)] opacity-0 group-hover:opacity-100"
        }`}
      />
    </div>
  );
}

interface HorizontalSectionResizerProps {
  onDragStart: () => void;
  onDragDelta: (dy: number) => void;
  onDragEnd?: () => void;
  onReset?: () => void;
  title: string;
  ariaLabel: string;
}

export function HorizontalSectionResizer({
  onDragStart,
  onDragDelta,
  onDragEnd,
  onReset,
  title,
  ariaLabel,
}: HorizontalSectionResizerProps) {
  const [dragging, setDragging] = useState(false);
  const draggingRef = useRef(false);
  const startYRef = useRef(0);
  const pointerIdRef = useRef<number | null>(null);
  const captureElRef = useRef<HTMLDivElement | null>(null);
  const callbacksRef = useRef({ onDragStart, onDragDelta, onDragEnd });
  callbacksRef.current = { onDragStart, onDragDelta, onDragEnd };

  useEffect(() => {
    const handleMove = (e: PointerEvent) => {
      if (!draggingRef.current) return;
      if (pointerIdRef.current !== null && e.pointerId !== pointerIdRef.current) return;
      callbacksRef.current.onDragDelta(e.clientY - startYRef.current);
    };

    const stopDrag = (e?: Event) => {
      if (!draggingRef.current) return;
      if (
        e instanceof PointerEvent &&
        pointerIdRef.current !== null &&
        e.pointerId !== pointerIdRef.current
      ) {
        return;
      }
      const pid = pointerIdRef.current;
      const el = captureElRef.current;
      pointerIdRef.current = null;
      captureElRef.current = null;
      if (el && pid !== null) {
        try {
          if (el.hasPointerCapture?.(pid)) {
            el.releasePointerCapture(pid);
          }
        } catch {}
      }
      draggingRef.current = false;
      setDragging(false);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
      callbacksRef.current.onDragEnd?.();
    };

    window.addEventListener("pointermove", handleMove);
    window.addEventListener("pointerup", stopDrag);
    window.addEventListener("pointercancel", stopDrag);
    window.addEventListener("blur", stopDrag);
    return () => {
      window.removeEventListener("pointermove", handleMove);
      window.removeEventListener("pointerup", stopDrag);
      window.removeEventListener("pointercancel", stopDrag);
      window.removeEventListener("blur", stopDrag);
      if (draggingRef.current) {
        draggingRef.current = false;
        document.body.style.cursor = "";
        document.body.style.userSelect = "";
      }
    };
  }, []);

  return (
    <div
      role="separator"
      aria-orientation="horizontal"
      aria-label={ariaLabel}
      title={title}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        pointerIdRef.current = e.pointerId;
        captureElRef.current = e.currentTarget;
        try {
          e.currentTarget.setPointerCapture(e.pointerId);
        } catch {}
        startYRef.current = e.clientY;
        draggingRef.current = true;
        setDragging(true);
        document.body.style.cursor = "row-resize";
        document.body.style.userSelect = "none";
        callbacksRef.current.onDragStart();
      }}
      onDoubleClick={(e) => {
        e.preventDefault();
        onReset?.();
      }}
      className="h-3.5 -my-0.5 w-full cursor-row-resize relative z-10 group select-none flex items-center justify-center touch-none"
    >
      <div
        className={`w-full h-[1px] transition-colors ${
          dragging
            ? "bg-[var(--cds-fill-accent)]"
            : "bg-[var(--cds-alpha-2)] group-hover:bg-[var(--cds-fill-accent)]/60"
        }`}
      />
      <div
        className={`absolute h-[3px] rounded-full transition-all pointer-events-none ${
          dragging
            ? "w-10 bg-[var(--cds-fill-accent)]"
            : "w-8 bg-[var(--cds-alpha-3)] group-hover:w-10 group-hover:bg-[var(--cds-fill-accent)]"
        }`}
      />
    </div>
  );
}

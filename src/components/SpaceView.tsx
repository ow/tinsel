import { useEffect, useRef, useState } from "react";
import type { MapLed, MapString, MapView } from "../api";
import { cx } from "./ui";

/** Red for a guess through amber to green for pinned down, as the lights show it. */
export function confidenceColor(c: number) {
  const k = Math.max(0, Math.min(1, c));
  const r = k < 0.5 ? 255 : Math.round(255 * (2 - 2 * k));
  const g = k < 0.5 ? Math.round(255 * 2 * k) : 255;
  return `rgb(${r},${Math.round(g * 0.85)},40)`;
}

const STRING_COLORS = [
  "#ffb547",
  "#5cc8ff",
  "#c084fc",
  "#4ade80",
  "#f472b6",
  "#facc15",
  "#38bdf8",
  "#fb923c",
];

export function stringColor(i: number) {
  return STRING_COLORS[i % STRING_COLORS.length];
}

/**
 * The map in space, to turn by dragging: every LED as a dot (coloured by
 * how sure its place is, or by string) and a marker where each camera
 * stood. Drawn on a plain canvas; a few thousand dots need nothing more.
 */
export function SpaceView({
  leds,
  strings,
  views,
  colorBy,
  className,
}: {
  leds: MapLed[];
  strings: MapString[];
  views: MapView[];
  colorBy: "confidence" | "string";
  className?: string;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  // Turned a little to the side and seen from slightly above, so depth
  // shows before anything is dragged.
  const [turn, setTurn] = useState({ yaw: -0.5, pitch: 0.22 });
  const drag = useRef<{ x: number; y: number } | null>(null);
  const [size, setSize] = useState({ w: 0, h: 0 });

  useEffect(() => {
    const el = canvas.current;
    if (!el) return;
    const observer = new ResizeObserver(() =>
      setSize({ w: el.clientWidth, h: el.clientHeight }),
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const el = canvas.current;
    const ctx = el?.getContext("2d");
    if (!el || !ctx || !size.w || !size.h) return;
    const dpr = window.devicePixelRatio || 1;
    el.width = Math.round(size.w * dpr);
    el.height = Math.round(size.h * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, size.w, size.h);

    const [sy, cy] = [Math.sin(turn.yaw), Math.cos(turn.yaw)];
    const [sp, cp] = [Math.sin(turn.pitch), Math.cos(turn.pitch)];
    // The lights span about one unit around the origin; the eye stands
    // back far enough to keep them all in view however they're turned.
    const eye = 2.6;
    const zoom = Math.min(size.w, size.h) * 1.9;
    const project = (p: readonly number[]) => {
      const x = p[0] * cy + p[2] * sy;
      const z0 = -p[0] * sy + p[2] * cy;
      const y = p[1] * cp - z0 * sp;
      const z = p[1] * sp + z0 * cp;
      const k = zoom / (eye - z);
      return { x: size.w / 2 + x * k, y: size.h / 2 - y * k, z, k };
    };

    // The ground under the lights, for a sense of which way is up.
    const floor = leds.reduce((m, l) => Math.min(m, l[1]), 0) - 0.02;
    ctx.strokeStyle = "rgba(255,255,255,0.07)";
    ctx.lineWidth = 1;
    for (let i = -3; i <= 3; i++) {
      for (const [a, b] of [
        [
          [i / 5, floor, -0.6],
          [i / 5, floor, 0.6],
        ],
        [
          [-0.6, floor, i / 5],
          [0.6, floor, i / 5],
        ],
      ]) {
        const [p, q] = [project(a), project(b)];
        ctx.beginPath();
        ctx.moveTo(p.x, p.y);
        ctx.lineTo(q.x, q.y);
        ctx.stroke();
      }
    }

    const starts: number[] = [];
    strings.reduce((at, s) => (starts.push(at), at + s.ledCount), 0);
    const stringOf = (i: number) => {
      let s = 0;
      while (s + 1 < starts.length && starts[s + 1] <= i) s++;
      return s;
    };
    const dots = leds
      .map((l, i) => ({ l, i, p: project([l[0], l[1], l[2]]) }))
      .filter((d) => d.l[4] !== "unknown")
      .sort((a, b) => a.p.z - b.p.z);
    for (const { l, i, p } of dots) {
      const guessed = l[4] === "between";
      ctx.globalAlpha = guessed ? 0.55 : 1;
      ctx.fillStyle =
        colorBy === "string" ? stringColor(stringOf(i)) : confidenceColor(l[3]);
      ctx.beginPath();
      ctx.arc(p.x, p.y, Math.max(1.2, p.k * 0.0042), 0, Math.PI * 2);
      ctx.fill();
    }
    ctx.globalAlpha = 1;

    // Where each camera stood, pointing the way it looked. They stand well
    // outside the lights, so they are drawn pulled in to the edge of view.
    views.forEach((v, n) => {
      if (!v.position || !v.forward) return;
      const reach = Math.hypot(...v.position);
      const pull = reach > 0.95 ? 0.95 / reach : 1;
      const at = v.position.map((c) => c * pull);
      const p = project(at);
      const tip = project(at.map((c, k) => c + v.forward![k] * 0.12));
      ctx.strokeStyle = "rgba(255,255,255,0.75)";
      ctx.fillStyle = "rgba(20,22,30,0.9)";
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.moveTo(p.x, p.y);
      ctx.lineTo(tip.x, tip.y);
      ctx.stroke();
      ctx.beginPath();
      ctx.arc(p.x, p.y, 9, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
      ctx.fillStyle = "white";
      ctx.font = "600 10px Inter, system-ui, sans-serif";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(String(n + 1), p.x, p.y + 0.5);
    });
  }, [leds, strings, views, colorBy, turn, size]);

  const placed = leds.filter((l) => l[4] !== "unknown").length;
  return (
    <canvas
      ref={canvas}
      role="img"
      aria-label={`The map in space: ${placed} of ${leds.length} LEDs placed. Drag to turn it.`}
      className={cx(
        "block w-full cursor-grab touch-none rounded-xl bg-gradient-to-b from-night to-ink active:cursor-grabbing",
        className,
      )}
      onPointerDown={(e) => {
        drag.current = { x: e.clientX, y: e.clientY };
        e.currentTarget.setPointerCapture(e.pointerId);
      }}
      onPointerMove={(e) => {
        const from = drag.current;
        if (!from) return;
        const [dx, dy] = [e.clientX - from.x, e.clientY - from.y];
        drag.current = { x: e.clientX, y: e.clientY };
        setTurn((t) => ({
          yaw: t.yaw + dx * 0.008,
          pitch: Math.max(-1.4, Math.min(1.4, t.pitch + dy * 0.008)),
        }));
      }}
      onPointerUp={() => (drag.current = null)}
      onPointerCancel={() => (drag.current = null)}
    />
  );
}

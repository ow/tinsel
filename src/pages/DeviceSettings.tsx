import { useEffect, useMemo, useState } from "react";
import {
  Crosshair,
  Download,
  Merge,
  RefreshCw,
  Scissors,
  SlidersHorizontal,
  Trash2,
  TriangleAlert,
} from "lucide-react";
import {
  api,
  del,
  post,
  put,
  type AppState,
  type Device,
  type DeviceKind,
  type DeviceStatus,
  type DiscoveredDevice,
} from "../api";
import {
  addDiscoveredDevices,
  discoveryModel,
  discoveryName,
} from "../discovery";
import { StringMap } from "../components/StringMap";
import {
  LIGHT_COLORS,
  boundaries,
  drawPositions,
  findOutliers,
  fixOutlier,
  ledsLabel,
  mappedPoints,
  moveBoundary,
  owners,
  rangeProblem,
  type Outlier,
  type Range,
} from "../ranges";
import { Link, useApp } from "../main";
import {
  Badge,
  Button,
  Dialog,
  Field,
  Input,
  Section,
  Select,
  Slider,
  Toggle,
  useAction,
} from "../components/ui";
import { outputLabel, statusTone } from "./Lights";

export function AddDevice({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (v: boolean) => void;
}) {
  const { state, reload } = useApp();
  const { run, busy } = useAction();
  const [name, setName] = useState("");
  const [ip, setIp] = useState("");
  const [kind, setKind] = useState<DeviceKind>("twinkly");
  const [found, setFound] = useState<DiscoveredDevice[]>([]);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [saved, setSaved] = useState<Record<string, Device>>({});
  const [issues, setIssues] = useState<Record<string, string>>({});
  const [discovering, setDiscovering] = useState(false);
  const [scanned, setScanned] = useState(false);
  const [adding, setAdding] = useState(false);
  const [problem, setProblem] = useState<string>();
  const [batchStatus, setBatchStatus] = useState("");
  const registered = new Map(
    [...state.devices, ...Object.values(saved)].map((d) => [d.ip, d]),
  );
  const available = found.filter((d) => !registered.has(d.ip));
  const existing = found.filter((d) => registered.has(d.ip));
  const batch = available.filter((d) => selected.has(d.ip));
  const allSelected = available.length > 0 && batch.length === available.length;

  const discover = async () => {
    setDiscovering(true);
    setBatchStatus("");
    setProblem(undefined);
    try {
      const { devices } = await api<{ devices: DiscoveredDevice[] }>(
        "/devices/discover",
      );
      const rows = [...new Map(devices.map((d) => [d.ip, d])).values()].sort(
        (a, b) =>
          discoveryName(a).localeCompare(discoveryName(b)) ||
          a.ip.localeCompare(b.ip, undefined, { numeric: true }),
      );
      setFound(rows);
      setSelected(
        (prior) =>
          new Set(rows.filter((d) => prior.has(d.ip)).map((d) => d.ip)),
      );
      setScanned(true);
    } catch (error) {
      setProblem(
        error instanceof Error ? error.message : "Couldn’t scan for lights.",
      );
    } finally {
      setDiscovering(false);
    }
  };

  const addSelected = async () => {
    if (!batch.length || adding) return;
    setAdding(true);
    setProblem(undefined);
    setIssues({});
    setBatchStatus("");
    let registeredCount = 0;
    try {
      await addDiscoveredDevices(
        batch,
        () => api<AppState>("/state"),
        (name, ip) => post<Device>("/devices", { name, ip, kind: "twinkly" }),
        (result) => {
          if ("error" in result) {
            setIssues((before) => ({ ...before, [result.ip]: result.error }));
            return;
          }
          registeredCount++;
          setSaved((before) => ({ ...before, [result.ip]: result.device }));
          setSelected(
            (before) => new Set([...before].filter((ip) => ip !== result.ip)),
          );
          const warning = result.warning;
          if (warning)
            setIssues((before) => ({ ...before, [result.ip]: warning }));
        },
      );
      setBatchStatus(
        `${registeredCount} of ${batch.length} selected ${batch.length === 1 ? "light is" : "lights are"} in Glimmer.`,
      );
    } catch (error) {
      setProblem(
        error instanceof Error
          ? error.message
          : "Couldn’t verify which lights were added.",
      );
    } finally {
      try {
        await reload();
      } finally {
        setAdding(false);
      }
    }
  };

  const deviceDetails = (d: DiscoveredDevice, savedName?: string) => {
    const title = savedName ?? discoveryName(d);
    const model = discoveryModel(d);
    const specs = [
      title === model ? null : model,
      d.leds ? `${d.leds} LEDs` : null,
      found.filter((row) => discoveryName(row) === discoveryName(d)).length > 1
        ? `Address ends in .${d.ip.split(".").at(-1)}`
        : null,
    ]
      .filter(Boolean)
      .join(" · ");
    return (
      <span className="min-w-0 break-words">
        <span className="block font-medium">{title}</span>
        {specs && <span className="block text-xs text-muted">{specs}</span>}
        {issues[d.ip] && (
          <span className="mt-1 block text-xs text-glow">{issues[d.ip]}</span>
        )}
      </span>
    );
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(value) => {
        if (adding) return;
        if (!value) {
          setSaved({});
          setSelected(new Set());
          setIssues({});
          setBatchStatus("");
        }
        onOpenChange(value);
      }}
      title="Add a device"
      description={
        kind === "lifx"
          ? "Find the bulb’s address in the LIFX app or your router."
          : "Find Twinkly lights already on Wi-Fi, or enter an address manually."
      }
    >
      <form
        className="space-y-4"
        onSubmit={async (e) => {
          e.preventDefault();
          if (adding || discovering || !name.trim() || !ip.trim()) return;
          const ok = await run(
            () => post("/devices", { name, ip, kind }),
            "Device added",
          );
          await reload();
          if (ok) {
            onOpenChange(false);
            setName("");
            setIp("");
          }
        }}
      >
        <Field label="Type">
          <Select
            label="Device type"
            value={kind}
            onChange={(v) => {
              if (!adding) setKind(v as DeviceKind);
            }}
            options={[
              { value: "twinkly", label: "Twinkly string" },
              { value: "lifx", label: "LIFX bulb" },
            ]}
          />
        </Field>
        {kind === "twinkly" && (
          <fieldset
            className="space-y-3 rounded-xl bg-raised p-3 ring-1 ring-line"
            disabled={busy || adding || discovering}
          >
            <legend className="sr-only">Find lights</legend>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-sm font-semibold">Find lights</span>
              <Button
                type="button"
                variant="subtle"
                size="sm"
                onClick={discover}
              >
                {discovering
                  ? "Scanning…"
                  : scanned
                    ? "Scan again"
                    : "Scan network"}
              </Button>
            </div>
            <div
              role="status"
              className={batchStatus ? "text-sm text-soft" : "sr-only"}
            >
              {batchStatus}
            </div>
            {problem && (
              <p role="alert" className="text-sm text-bad">
                {problem}
              </p>
            )}
            {scanned && !found.length && !discovering && !problem && (
              <p className="text-sm text-muted">
                No Twinkly lights found. Check that they’re powered on and on
                the same network as the server.
              </p>
            )}
            {available.length > 0 && (
              <>
                <div className="flex items-center justify-between gap-3">
                  <p className="text-xs font-medium text-muted">
                    Found on your network
                  </p>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    onClick={() =>
                      setSelected(
                        allSelected
                          ? new Set()
                          : new Set(available.map((d) => d.ip)),
                      )
                    }
                  >
                    {allSelected ? "Deselect all" : "Select all"}
                  </Button>
                </div>
                <ul className="max-h-[40dvh] divide-y divide-line overflow-y-auto rounded-xl bg-panel px-3 ring-1 ring-line overscroll-contain">
                  {available.map((d) => (
                    <li key={d.ip}>
                      <label className="flex min-h-12 cursor-pointer items-center gap-3 py-2 text-sm">
                        <input
                          type="checkbox"
                          className="size-4 shrink-0 accent-glow"
                          checked={selected.has(d.ip)}
                          onChange={(e) => {
                            const checked = e.target.checked;
                            setSelected((before) => {
                              const after = new Set(before);
                              if (checked) after.add(d.ip);
                              else after.delete(d.ip);
                              return after;
                            });
                          }}
                        />
                        {deviceDetails(d)}
                      </label>
                    </li>
                  ))}
                </ul>
                <Button
                  type="button"
                  variant="primary"
                  className="w-full"
                  onClick={addSelected}
                  disabled={!batch.length || adding}
                >
                  {adding
                    ? "Adding lights…"
                    : batch.length
                      ? `Add selected (${batch.length})`
                      : "Add selected"}
                </Button>
              </>
            )}
            {existing.length > 0 && (
              <div>
                <p className="text-xs font-medium text-muted">
                  Already in Glimmer
                </p>
                <ul className="mt-2 divide-y divide-line">
                  {existing.map((d) => (
                    <li
                      className="flex min-h-11 items-center gap-3 py-2 text-sm"
                      key={d.ip}
                    >
                      <span aria-hidden="true" className="text-muted">
                        ✓
                      </span>
                      {deviceDetails(d, registered.get(d.ip)?.name)}
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </fieldset>
        )}
        <div className="border-t border-line pt-3 text-xs font-medium text-muted">
          Add manually
        </div>
        <Field label="Name" hint="Also the light's MQTT id in homectl.">
          <Input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="Living room curtain"
            autoFocus
          />
        </Field>
        <Field label="IP address">
          <Input
            value={ip}
            onChange={(e) => setIp(e.target.value)}
            placeholder="192.0.2.20"
            inputMode="decimal"
          />
        </Field>
        <Button
          variant="primary"
          className="w-full"
          disabled={busy || discovering || adding || !name.trim() || !ip.trim()}
        >
          {busy ? "Contacting the device…" : "Add"}
        </Button>
      </form>
    </Dialog>
  );
}

function lifxName(product?: number) {
  if (product === 57 || product === 68) return "Candle Colour";
  return product ? `product ${product}` : "bulb";
}

function Stat({ label, value }: { label: string; value: React.ReactNode }) {
  return (
    <div>
      <div className="text-[11px] font-semibold tracking-wide text-muted uppercase">
        {label}
      </div>
      <div className="mt-0.5 text-sm">{value}</div>
    </div>
  );
}

/** Settings for one string, shown with each of its lights' settings. */
export function StringSettings({
  device,
  status,
  onRemoved,
}: {
  device: Device;
  status?: DeviceStatus;
  onRemoved: () => void;
}) {
  const { reload } = useApp();
  const { run, busy } = useAction();
  const [draft, setDraft] = useState(device);
  useEffect(() => setDraft(device), [device]);
  const changed = useMemo(
    () => JSON.stringify(draft) !== JSON.stringify(device),
    [draft, device],
  );
  /** First LED to light while finding LEDs, null when not finding. */
  const [identifying, setIdentifying] = useState<number | null>(null);
  const [splitting, setSplitting] = useState(false);
  const info = device.info;
  const lifx = device.kind === "lifx";
  const rgbw = device.output.order.length === 4;
  const zones = device.ledCount;
  const out = draft.output;
  const setOut = (o: Partial<Device["output"]>) =>
    setDraft({ ...draft, output: { ...draft.output, ...o } });

  return (
    <div>
      <div className="flex flex-wrap items-center gap-3 border-b border-line pb-4">
        <div className="min-w-0 flex-1">
          <p className="text-sm text-muted">
            {device.ip}
            {lifx
              ? device.lifx &&
                ` · LIFX ${lifxName(device.lifx.product)} · firmware 0x${device.lifx.firmware
                  .toString(16)
                  .padStart(8, "0")}`
              : info?.product_code && ` · ${info.product_code}`}
            {zones > 0 &&
              ` · ${zones} ${lifx ? "zones" : `${rgbw ? "RGBW" : "RGB"} LEDs`}`}
          </p>
        </div>
        <Badge
          tone={
            device.enabled
              ? statusTone(status?.output, status?.online)
              : "muted"
          }
        >
          {device.enabled
            ? outputLabel(status?.output, status?.online)
            : "Disabled"}
        </Badge>
        <Toggle
          label={`${device.name} enabled`}
          checked={device.enabled}
          onChange={(v) =>
            run(async () => {
              await put(`/devices/${device.id}`, { ...device, enabled: v });
              await reload();
            })
          }
        />
      </div>

      <div className="space-y-6 pt-5">
        {!device.enabled && (
          <p className="text-sm text-muted">
            Disabled devices are left alone: the app never contacts them. Enable
            it to control its lights.
          </p>
        )}
        {device.enabled && status && (
          <div className="grid grid-cols-2 gap-4 sm:grid-cols-5">
            <Stat label="Reachable" value={status.online ? "Yes" : "No"} />
            <Stat label="Mode" value={status.mode ?? "–"} />
            <Stat
              label={lifx ? "Frame rate" : "Rendered / sent locally"}
              value={
                status.output !== "live"
                  ? "–"
                  : lifx
                    ? `${status.fps.toFixed(1)} fps`
                    : `${status.fps.toFixed(1)} / ${status.localFps?.toFixed(1) ?? "–"} fps`
              }
            />
            <Stat label="Late frames" value={status.lateFrames} />
            {lifx ? (
              <Stat label="Zones" value={zones} />
            ) : (
              <Stat label="Movie" value={status.movie ?? "–"} />
            )}
          </div>
        )}
        {device.enabled && !lifx && status?.localFps !== undefined && (
          <div className="flex flex-wrap items-center justify-between gap-3 text-sm">
            <p className="text-muted">
              Last 7,200 live frames, including packet counts and timing. Local
              sends don’t confirm delivery.
            </p>
            <a
              href={`/api/devices/${encodeURIComponent(device.id)}/playback`}
              download={`${device.id}-playback.json`}
              className="inline-flex items-center gap-2 font-medium text-glow hover:underline"
            >
              <Download size={16} /> Download playback trace
            </a>
          </div>
        )}
        {device.enabled && status?.startup && (
          <Section title="Last playback start">
            <div className="grid grid-cols-2 gap-4 sm:grid-cols-3">
              <Stat
                label="Shared start tick"
                value={status.startup.startTickMs}
              />
              <Stat
                label="First local UDP send"
                value={
                  status.startup.firstLocalSendMs === null
                    ? "None yet"
                    : `${status.startup.firstLocalSendMs} ms after start`
                }
              />
              <Stat
                label="Rendered frames"
                value={status.startup.attemptedFrames}
              />
              <Stat
                label="Sent locally"
                value={status.startup.locallySentFrames}
              />
              <Stat
                label="No token or socket / failed"
                value={`${status.startup.notReadyFrames} / ${status.startup.failedFrames}`}
              />
              <Stat
                label="Late render ticks"
                value={status.startup.lateFrames}
              />
            </div>
            <p className="mt-3 text-sm text-muted">
              First 20 seconds only. Compare lights with the same start tick. A
              local send does not mean the controller received or displayed it.
            </p>
          </Section>
        )}
        {status?.error && device.enabled && (
          <p className="flex items-start gap-2 rounded-xl bg-bad/10 px-4 py-3 text-sm text-bad">
            <TriangleAlert size={16} className="mt-0.5 shrink-0" />{" "}
            {status.error}
          </p>
        )}

        <Section
          title={lifx ? "Lights on this device" : "Lights on this string"}
          action={
            device.ledCount > 0 && (
              <div className="flex items-center gap-2">
                {device.enabled && (
                  <Button
                    size="sm"
                    onClick={() =>
                      void post(`/devices/${device.id}/identify`, {
                        flash: true,
                      }).catch(() => {})
                    }
                  >
                    Identify
                  </Button>
                )}
                <Button size="sm" onClick={() => setSplitting(true)}>
                  <Scissors size={14} /> Split off a part
                </Button>
              </div>
            )
          }
        >
          <LightsOnString device={device} onFind={setIdentifying} />
        </Section>

        {lifx ? (
          <Section title="Output">
            <Field
              label={`Frame rate limit: ${draft.maxFps.toFixed(0)} fps`}
              hint="Lower it if animation looks uneven over Wi-Fi."
            >
              <Slider
                label="Frame rate limit"
                value={draft.maxFps}
                min={5}
                max={40}
                step={1}
                onChange={(v) => setDraft({ ...draft, maxFps: v })}
              />
            </Field>
            <Field
              label={`Frame blending: ${draft.lifxBlendMs} ms`}
              hint="Crossfades each animation frame into the next, using the bulb's own transition engine. 0 snaps; longer looks smoother but lags a little."
            >
              <Slider
                label="Frame blending"
                value={draft.lifxBlendMs}
                min={0}
                max={300}
                step={10}
                onChange={(v) => setDraft({ ...draft, lifxBlendMs: v })}
              />
            </Field>
            <p className="mt-3 text-xs text-muted">
              The bulb does its own gamma and white balance. Near-white colours
              go to the CCT LEDs at their temperature; the rest use the colour
              LEDs.
            </p>
          </Section>
        ) : (
          <Section title="Output">
            <div className="grid gap-5 sm:grid-cols-2">
              <Field
                label={`Frame rate limit: ${draft.maxFps.toFixed(0)} fps`}
                hint="Lower it if animation looks uneven over Wi-Fi."
              >
                <Slider
                  label="Frame rate limit"
                  value={draft.maxFps}
                  min={5}
                  max={40}
                  step={1}
                  onChange={(v) => setDraft({ ...draft, maxFps: v })}
                />
              </Field>
              <Field
                label={`Gamma: ${out.gamma.toFixed(2)}`}
                hint="Higher gives deeper darks and richer colours."
              >
                <Slider
                  label="Gamma"
                  value={out.gamma}
                  min={1}
                  max={3.2}
                  step={0.05}
                  onChange={(v) => setOut({ gamma: v })}
                />
              </Field>
              {rgbw && (
                <Field
                  label={`White LED share: ${Math.round(out.white * 100)}%`}
                  hint="How much of pale colours comes from the white LED."
                >
                  <Slider
                    label="White share"
                    value={out.white}
                    min={0}
                    max={1}
                    step={0.05}
                    onChange={(v) => setOut({ white: v })}
                  />
                </Field>
              )}
              <Field
                label="Channel order"
                hint={`Byte order the string expects (${rgbw ? "usually WRGB" : "usually RGB"}).`}
              >
                <Input
                  value={out.order}
                  onChange={(e) =>
                    setOut({ order: e.target.value.toUpperCase() })
                  }
                  className="font-mono"
                />
              </Field>
              <div className="space-y-2 sm:col-span-2">
                <span className="text-[13px] font-medium text-soft">
                  White balance
                </span>
                <div className="grid grid-cols-3 gap-4">
                  {(["Red", "Green", "Blue"] as const).map((c, i) => (
                    <div key={c}>
                      <div className="flex justify-between text-xs text-muted">
                        <span>{c}</span>
                        <span className="font-mono">
                          {out.gains[i].toFixed(2)}
                        </span>
                      </div>
                      <Slider
                        label={`${c} gain`}
                        value={out.gains[i]}
                        min={0}
                        max={1.5}
                        step={0.01}
                        onChange={(v) => {
                          const g = [...out.gains] as [number, number, number];
                          g[i] = v;
                          setOut({ gains: g });
                        }}
                      />
                    </div>
                  ))}
                </div>
              </div>
            </div>
          </Section>
        )}

        {!lifx && (
          <Section title="Stored movies">
            <div className="space-y-4">
              <label className="flex items-start justify-between gap-4">
                <span>
                  <span className="block text-sm font-medium">
                    Play looping effects from the string's memory
                  </span>
                  <span className="block text-xs text-muted">
                    Effects that repeat are rendered once and uploaded as a
                    movie, so they play perfectly smoothly even if Wi-Fi is
                    patchy. Transitions are still streamed.
                  </span>
                </span>
                <Toggle
                  label="Prefer movies"
                  checked={draft.preferMovies}
                  onChange={(v) => setDraft({ ...draft, preferMovies: v })}
                />
              </label>
              <label className="flex items-start justify-between gap-4">
                <span>
                  <span className="block text-sm font-medium">
                    Allow erasing the string's movie memory when it's full
                  </span>
                  <span className="block text-xs text-muted">
                    The firmware can only erase everything at once, including
                    effects saved from the Twinkly app.
                  </span>
                </span>
                <Toggle
                  label="Allow clearing movies"
                  checked={draft.allowClearingMovies}
                  onChange={(v) =>
                    setDraft({ ...draft, allowClearingMovies: v })
                  }
                />
              </label>
              {info?.movie_capacity && (
                <p className="text-xs text-muted">
                  Movie memory: {info.movie_capacity} frames.
                </p>
              )}
            </div>
          </Section>
        )}

        <div className="flex flex-wrap gap-2">
          <Button
            variant="primary"
            disabled={!changed || busy}
            onClick={async () => {
              if (await run(() => put(`/devices/${device.id}`, draft), "Saved"))
                reload();
            }}
          >
            Save
          </Button>
          {changed && (
            <Button variant="ghost" onClick={() => setDraft(device)}>
              Undo changes
            </Button>
          )}
          <Button
            disabled={busy || !device.enabled}
            onClick={async () => {
              if (
                await run(
                  () => post(`/devices/${device.id}/refresh`),
                  lifx ? "Read from the bulb" : "Read from the string",
                )
              )
                reload();
            }}
          >
            <RefreshCw size={14} />{" "}
            {lifx ? "Read zones" : "Read LEDs and mapping"}
          </Button>
          {!lifx && (
            <Button
              variant="danger"
              disabled={busy || !device.enabled}
              onClick={() => {
                if (
                  !confirm(
                    `Erase every movie stored on ${device.name}, including ones from the Twinkly app?`,
                  )
                )
                  return;
                run(
                  () => post(`/devices/${device.id}/clear-movies`),
                  "Erasing movies",
                );
              }}
            >
              Erase stored movies
            </Button>
          )}
          <Button
            variant="danger"
            className="ml-auto"
            disabled={busy}
            onClick={async () => {
              if (
                !confirm(`Remove ${device.name} and its lights from the app?`)
              )
                return;
              if (await run(() => del(`/devices/${device.id}`), "Removed")) {
                await reload();
                onRemoved();
              }
            }}
          >
            <Trash2 size={14} /> Remove
          </Button>
        </div>
      </div>
      {identifying !== null && (
        <Identify
          device={device}
          initial={identifying}
          onClose={() => setIdentifying(null)}
        />
      )}
      {splitting && (
        <Split device={device} onClose={() => setSplitting(false)} />
      )}
    </div>
  );
}

const colorOf = (i: number) => LIGHT_COLORS[i % LIGHT_COLORS.length];

function Dot({ color, dim }: { color: string; dim?: boolean }) {
  return (
    <span
      className="inline-block size-2.5 shrink-0 rounded-full"
      style={{
        background: color,
        opacity: dim ? 0.25 : 1,
        boxShadow: dim ? undefined : `0 0 8px ${color}`,
      }}
      aria-hidden
    />
  );
}

/** The string's lights as ranges, in LED order. */
function useRanges(device: Device): Range[] {
  const { state } = useApp();
  return useMemo(
    () =>
      state.fixtures
        .filter((f) => f.fixture.deviceId === device.id)
        .map(({ fixture: f }) => ({
          id: f.id,
          name: f.name,
          start: f.start,
          count: f.count,
        }))
        .sort((a, b) => a.start - b.start || a.name.localeCompare(b.name)),
    [state.fixtures, device.id],
  );
}

/** Mapped positions (null without a mapping) and where to draw each LED. */
function useStringView(device: Device) {
  const points = useMemo(
    () => mappedPoints(device.layout, device.ledCount),
    [device.layout, device.ledCount],
  );
  const view = useMemo(
    () => drawPositions(points, device.ledCount),
    [points, device.ledCount],
  );
  return { points, ...view };
}

function OutlierHint({
  outlier,
  ranges,
  onFix,
}: {
  outlier: Outlier;
  ranges: Range[];
  onFix: () => void;
}) {
  const light = ranges[outlier.light];
  const other =
    outlier.neighbour !== null ? ranges[outlier.neighbour] : undefined;
  const one = outlier.leds.length === 1;
  return (
    <div
      role="note"
      className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-xl bg-warn/10 px-4 py-3 text-sm text-warn ring-1 ring-warn/25"
    >
      <p className="flex min-w-48 flex-1 items-start gap-2">
        <TriangleAlert size={16} className="mt-0.5 shrink-0" />
        <span>
          {ledsLabel(outlier.leds)} {one ? "sits" : "sit"} apart from the rest
          of {light.name}
          {other
            ? ` — ${one ? "it" : "they"} may belong to ${other.name}.`
            : " — the string's mapping may have a stray point."}
        </span>
      </p>
      {other && (
        <Button size="sm" onClick={onFix}>
          Move {one ? "it" : "them"} to {other.name}
        </Button>
      )}
    </div>
  );
}

/**
 * The string's lights on a map of its LEDs, with the boundaries between them
 * editable before saving.
 */
function LightsOnString({
  device,
  onFind,
}: {
  device: Device;
  onFind: (start: number) => void;
}) {
  const { reload } = useApp();
  const { run, busy } = useAction();
  const lifx = device.kind === "lifx";
  const saved = useRanges(device);
  const savedKey = JSON.stringify(saved);
  const [draft, setDraft] = useState(saved);
  useEffect(() => setDraft(JSON.parse(savedKey)), [savedKey]);
  const [exact, setExact] = useState(false);
  const { points, xy, aspect } = useStringView(device);
  const n = device.ledCount;
  const owner = useMemo(() => owners(draft, n), [draft, n]);
  const outliers = useMemo(
    () => (points ? findOutliers(points, draft) : []),
    [points, draft],
  );
  const rings = useMemo(
    () => new Set(outliers.flatMap((o) => o.leds)),
    [outliers],
  );
  const bounds = boundaries(draft);
  const problem = rangeProblem(draft, n);
  const changes = draft.filter(
    (r, i) => r.start !== saved[i]?.start || r.count !== saved[i]?.count,
  );
  const changed = changes.length > 0;
  const unassigned = owner.filter((o) => o < 0).length;
  const setRange = (i: number, r: Partial<Range>) =>
    setDraft((d) => d.map((x, j) => (j === i ? { ...x, ...r } : x)));

  const save = async () => {
    const ok = await run(
      () =>
        post(`/devices/${device.id}/lights`, {
          ranges: changes.map(({ id, start, count }) => ({ id, start, count })),
        }),
      "Saved",
    );
    if (ok) await reload();
  };
  const merge = async (from: Range, into: Range) => {
    if (
      !confirm(
        `Merge ${from.name} into ${into.name}? ${from.name} is removed, along with its homectl device; its ${lifx ? "zones" : "LEDs"} join ${into.name}.`,
      )
    )
      return;
    const start = Math.min(from.start, into.start);
    const ok = await run(
      () =>
        post(`/devices/${device.id}/lights`, {
          ranges: [{ id: into.id, start, count: from.count + into.count }],
          remove: [from.id],
        }),
      "Merged",
    );
    if (ok) await reload();
  };

  if (n === 0)
    return (
      <div className="space-y-2">
        {saved.map((r) => (
          <Link
            key={r.id}
            to={`/lights/${encodeURIComponent(r.id)}/settings`}
            className="flex items-center justify-between gap-3 rounded-xl bg-night px-4 py-3 ring-1 ring-line hover:ring-glow/40"
          >
            <span className="font-medium">{r.name}</span>
          </Link>
        ))}
      </div>
    );

  return (
    <div className="space-y-4">
      <StringMap
        xy={xy}
        aspect={aspect}
        owner={owner}
        colors={draft.map((_, i) => colorOf(i))}
        names={draft.map((r) => r.name)}
        rings={rings}
        unit={lifx ? "zone" : "LED"}
      />
      {!points && (
        <p className="text-xs text-muted">
          No mapping has been read from the string, so its LEDs are drawn in
          order, left to right. Map the string in the Twinkly app, then use
          “Read LEDs and mapping” to see them where they hang.
        </p>
      )}
      {!!device.layout?.repaired?.length && (
        <p className="text-xs text-muted">
          The Twinkly mapping put LED
          {device.layout.repaired.length > 1 ? "s" : ""}{" "}
          {device.layout.repaired.join(", ")} far from all the others, so{" "}
          {device.layout.repaired.length > 1 ? "they are" : "it is"} placed
          between {device.layout.repaired.length > 1 ? "their" : "its"}{" "}
          neighbours instead. Re-mapping the string in the Twinkly app fixes it
          for good.
        </p>
      )}

      <ul className="space-y-1.5">
        {draft.map((r, i) => (
          <li key={r.id}>
            <Link
              to={`/lights/${encodeURIComponent(r.id)}/settings`}
              className="flex items-center gap-3 rounded-xl bg-night px-4 py-2.5 ring-1 ring-line hover:ring-glow/40"
            >
              <Dot color={colorOf(i)} />
              <span className="min-w-0 flex-1 truncate font-medium">
                {r.name}
              </span>
              <span className="shrink-0 font-mono text-xs text-muted">
                {lifx ? "Zones" : "LEDs"} {r.start}–{r.start + r.count - 1}
                <span className="hidden sm:inline"> · {r.count}</span>
              </span>
            </Link>
          </li>
        ))}
        {unassigned > 0 && (
          <li className="flex items-center gap-3 px-4 py-1 text-xs text-muted">
            <Dot color="#ffffff" dim />
            {unassigned}{" "}
            {unassigned === 1
              ? `${lifx ? "zone is" : "LED is"}`
              : `${lifx ? "zones are" : "LEDs are"}`}{" "}
            not in any light
          </li>
        )}
      </ul>

      {outliers.map((o) => (
        <OutlierHint
          key={`${o.light}-${o.leds[0]}`}
          outlier={o}
          ranges={draft}
          onFix={() => setDraft((d) => fixOutlier(d, o))}
        />
      ))}

      {bounds.map((b) => {
        const lo = draft[b.before];
        const hi = draft[b.after];
        const end = hi.start + hi.count;
        const name = `boundary between ${lo.name} and ${hi.name}`;
        return (
          <div
            key={`${lo.id}|${hi.id}`}
            className="space-y-2 rounded-xl bg-night px-4 py-3 ring-1 ring-line"
          >
            <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 text-[13px]">
              <span className="flex min-w-0 items-center gap-1.5 font-medium text-soft">
                <Dot color={colorOf(b.before)} />
                <span className="truncate">{lo.name}</span>
                <span className="text-muted">→</span>
                <Dot color={colorOf(b.after)} />
                <span className="truncate">{hi.name}</span>
              </span>
              <span className="font-mono text-xs text-muted">
                ends {b.at - 1} · starts {b.at}
              </span>
            </div>
            <div className="flex items-center gap-2">
              <Button
                size="sm"
                aria-label={`Move the ${name} one LED down`}
                disabled={b.at - 1 <= lo.start}
                onClick={() => setDraft((d) => moveBoundary(d, b, b.at - 1))}
              >
                −1
              </Button>
              <div className="min-w-0 flex-1">
                <Slider
                  label={`The ${name}`}
                  value={b.at}
                  min={lo.start + 1}
                  max={end - 1}
                  step={1}
                  onChange={(v) => setDraft((d) => moveBoundary(d, b, v))}
                />
              </div>
              <Button
                size="sm"
                aria-label={`Move the ${name} one LED up`}
                disabled={b.at + 1 >= end}
                onClick={() => setDraft((d) => moveBoundary(d, b, b.at + 1))}
              >
                +1
              </Button>
            </div>
          </div>
        );
      })}

      {exact && (
        <div className="space-y-2">
          {draft.map((r, i) => {
            const before = bounds.find((b) => b.after === i);
            const after = bounds.find((b) => b.before === i);
            const into = before
              ? saved[before.before]
              : after
                ? saved[after.after]
                : undefined;
            return (
              <div
                key={r.id}
                className="flex flex-wrap items-end gap-3 rounded-xl bg-night px-4 py-3 ring-1 ring-line"
              >
                <span className="flex w-full items-center gap-2 text-sm font-medium sm:w-40">
                  <Dot color={colorOf(i)} />
                  <span className="truncate">{r.name}</span>
                </span>
                <label className="w-24 space-y-1">
                  <span className="text-xs text-muted">
                    {lifx ? "First zone" : "First LED"}
                  </span>
                  <Input
                    type="number"
                    min={0}
                    max={n - 1}
                    value={r.start}
                    aria-label={`${r.name} first ${lifx ? "zone" : "LED"}`}
                    onChange={(e) =>
                      setRange(i, { start: Math.round(Number(e.target.value)) })
                    }
                  />
                </label>
                <label className="w-24 space-y-1">
                  <span className="text-xs text-muted">
                    {lifx ? "Zones" : "LEDs"}
                  </span>
                  <Input
                    type="number"
                    min={1}
                    max={n}
                    value={r.count}
                    aria-label={`${r.name} LED count`}
                    onChange={(e) =>
                      setRange(i, { count: Math.round(Number(e.target.value)) })
                    }
                  />
                </label>
                <span className="pb-2.5 font-mono text-xs text-muted">
                  to {r.start + r.count - 1}
                </span>
                {into && (
                  <Button
                    size="sm"
                    variant="ghost"
                    className="ml-auto"
                    disabled={busy || changed}
                    title={changed ? "Save or undo your changes first" : ""}
                    onClick={() => merge(saved[i], into)}
                  >
                    <Merge size={14} /> Merge into {into.name}
                  </Button>
                )}
              </div>
            );
          })}
        </div>
      )}

      {problem && changed && (
        <p className="flex items-start gap-2 rounded-xl bg-bad/10 px-4 py-3 text-sm text-bad">
          <TriangleAlert size={16} className="mt-0.5 shrink-0" /> {problem}
        </p>
      )}

      <div className="flex flex-wrap items-center gap-2">
        {changed && (
          <>
            <Button
              variant="primary"
              size="sm"
              disabled={busy || !!problem}
              onClick={save}
            >
              Save split
            </Button>
            <Button variant="ghost" size="sm" onClick={() => setDraft(saved)}>
              Undo
            </Button>
          </>
        )}
        <Button size="sm" variant="ghost" onClick={() => setExact((v) => !v)}>
          <SlidersHorizontal size={14} />
          {exact ? "Hide exact ranges" : "Edit exact ranges"}
        </Button>
      </div>

      <div className="flex flex-wrap items-center gap-x-3 gap-y-2 border-t border-line pt-4">
        <Button
          size="sm"
          disabled={!device.enabled}
          onClick={() => onFind(outliers[0]?.leds[0] ?? bounds[0]?.at ?? 0)}
        >
          <Crosshair size={14} /> Light them up on{" "}
          {lifx ? "the bulb" : "the string"}
        </Button>
        <span className="min-w-48 flex-1 text-xs text-muted">
          Optional. The map works without touching{" "}
          {lifx ? "the bulb" : "the string"}; this lights the chosen{" "}
          {lifx ? "zones" : "LEDs"} on the real device, interrupting what it
          shows.
        </span>
      </div>
    </div>
  );
}

function Identify({
  device,
  initial,
  onClose,
}: {
  device: Device;
  initial: number;
  onClose: () => void;
}) {
  const [start, setStart] = useState(
    Math.min(Math.max(0, initial), device.ledCount - 1),
  );
  const [count, setCount] = useState(1);
  useEffect(() => {
    const t = setTimeout(
      () =>
        post(`/devices/${device.id}/identify`, { start, count }).catch(
          () => {},
        ),
      80,
    );
    return () => clearTimeout(t);
  }, [device.id, start, count]);
  useEffect(
    () => () => void post(`/devices/${device.id}/identify`, {}).catch(() => {}),
    [device.id],
  );
  return (
    <Dialog
      open
      onOpenChange={(v) => !v && onClose()}
      title={`Find ${device.kind === "lifx" ? "zones" : "LEDs"} on ${device.name}`}
      description={`This lights the real ${device.kind === "lifx" ? "bulb" : "string"}: the chosen ${device.kind === "lifx" ? "zones" : "LEDs"} turn white and the rest glow dim blue, interrupting what it shows. Closing this puts the lights back.`}
    >
      <div className="space-y-5">
        <Field label={`First LED: ${start}`}>
          <Slider
            label="First LED"
            value={start}
            min={0}
            max={device.ledCount - 1}
            step={1}
            onChange={setStart}
          />
        </Field>
        <LedStepper
          value={start}
          min={0}
          max={device.ledCount - 1}
          onChange={setStart}
          label="First LED"
        />
        <Field label={`How many: ${count}`}>
          <Slider
            label="How many"
            value={count}
            min={1}
            max={Math.min(60, device.ledCount)}
            step={1}
            onChange={setCount}
          />
        </Field>
        <Button className="w-full" onClick={onClose}>
          Done
        </Button>
      </div>
    </Dialog>
  );
}

/** −1 / +1 buttons and a number box for picking one LED precisely. */
function LedStepper({
  value,
  min,
  max,
  onChange,
  label,
}: {
  value: number;
  min: number;
  max: number;
  onChange: (v: number) => void;
  label: string;
}) {
  const clamp = (v: number) => Math.min(max, Math.max(min, Math.round(v)));
  return (
    <div className="flex gap-2">
      <Button
        size="sm"
        type="button"
        aria-label={`${label} one lower`}
        disabled={value <= min}
        onClick={() => onChange(clamp(value - 1))}
      >
        −1
      </Button>
      <Button
        size="sm"
        type="button"
        aria-label={`${label} one higher`}
        disabled={value >= max}
        onClick={() => onChange(clamp(value + 1))}
      >
        +1
      </Button>
      <Input
        type="number"
        min={min}
        max={max}
        value={value}
        aria-label={label}
        onChange={(e) => onChange(clamp(Number(e.target.value)))}
        className="h-8 w-24"
      />
    </div>
  );
}

function Split({ device, onClose }: { device: Device; onClose: () => void }) {
  const { reload } = useApp();
  const { run, busy } = useAction();
  const ranges = useRanges(device);
  const { points, xy, aspect } = useStringView(device);
  const last = ranges.reduce<Range | undefined>(
    (a, b) => (!a || b.start + b.count > a.start + a.count ? b : a),
    undefined,
  );
  const [at, setAt] = useState(
    last
      ? last.start + Math.floor(last.count / 2)
      : Math.floor(device.ledCount / 2),
  );
  const [name, setName] = useState(`${device.name} 2`);
  const index = ranges.findIndex((r) => at > r.start && at < r.start + r.count);
  const owner = ranges[index];
  const end = owner ? owner.start + owner.count : 0;
  // The string as it would be split, with the new light last.
  const preview = useMemo<Range[]>(
    () =>
      owner
        ? [
            ...ranges.map((r, i) =>
              i === index ? { ...r, count: at - r.start } : r,
            ),
            {
              id: "",
              name: name.trim() || "The new light",
              start: at,
              count: end - at,
            },
          ]
        : ranges,
    [ranges, owner, index, at, end, name],
  );
  const moving = useMemo(
    () =>
      owner
        ? new Set(Array.from({ length: end - at }, (_, i) => at + i))
        : null,
    [owner, at, end],
  );
  const outliers = useMemo(
    () =>
      points && owner
        ? findOutliers(points, preview).filter(
            (o) => o.light === index || o.light === ranges.length,
          )
        : [],
    [points, owner, preview, index, ranges.length],
  );
  return (
    <Dialog
      open
      onOpenChange={(v) => !v && onClose()}
      title="Split off a part"
      description={`The ${device.kind === "lifx" ? "zones" : "LEDs"} from the split point to the end of that light become a new light, with its own effects and its own homectl device.`}
      wide
    >
      <form
        className="space-y-5"
        onSubmit={async (e) => {
          e.preventDefault();
          if (!owner) return;
          const ok = await run(
            () =>
              post(`/devices/${device.id}/lights`, {
                ranges: [
                  { id: owner.id, start: owner.start, count: at - owner.start },
                ],
                create: { id: name.trim(), start: at, count: end - at },
              }),
            "Split",
          );
          await reload();
          if (ok) onClose();
        }}
      >
        <StringMap
          xy={xy}
          aspect={aspect}
          owner={owners(preview, device.ledCount)}
          colors={preview.map((_, i) => colorOf(i))}
          names={preview.map((r) => r.name)}
          focus={moving}
          rings={new Set(outliers.flatMap((o) => o.leds))}
          unit={device.kind === "lifx" ? "zone" : "LED"}
        />
        <div className="space-y-2">
          <Field
            label={`The new light starts at ${device.kind === "lifx" ? "zone" : "LED"} ${at}`}
            hint={
              owner
                ? `${device.kind === "lifx" ? "Zones" : "LEDs"} ${at}–${end - 1} of ${owner.name} (highlighted) become the new light.`
                : "Pick a point inside a light."
            }
          >
            <Slider
              label="Split point"
              value={at}
              min={1}
              max={device.ledCount - 1}
              step={1}
              onChange={setAt}
            />
          </Field>
          <LedStepper
            value={at}
            min={1}
            max={device.ledCount - 1}
            onChange={setAt}
            label="Split point"
          />
        </div>
        {outliers.map((o) => (
          <OutlierHint
            key={`${o.light}-${o.leds[0]}`}
            outlier={o}
            ranges={preview}
            onFix={() => setAt(fixOutlier(preview, o)[ranges.length].start)}
          />
        ))}
        <Field label="Name of the new light">
          <Input value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Button
          variant="primary"
          className="w-full"
          disabled={busy || !owner || !name.trim()}
        >
          Split
        </Button>
      </form>
    </Dialog>
  );
}

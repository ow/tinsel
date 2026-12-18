import { useCallback, useEffect, useState } from "react";
import { ArrowLeft, Plus, Smartphone, Trash2 } from "lucide-react";
import {
  api,
  del,
  post,
  put,
  type MapDetail,
  type MapSummary,
  type MapView,
} from "../api";
import { useOnChange } from "../live";
import { Link, useApp, useRoute } from "../main";
import { SpaceView, stringColor } from "../components/SpaceView";
import {
  Badge,
  Button,
  Card,
  Dialog,
  Field,
  Input,
  Section,
  Toggle,
  useAction,
} from "../components/ui";

function useMaps() {
  const [maps, setMaps] = useState<MapSummary[] | null>(null);
  const load = useCallback(
    () =>
      api<MapSummary[]>("/maps")
        .then(setMaps)
        .catch(() => {}),
    [],
  );
  useEffect(() => void load(), [load]);
  useOnChange(load);
  return { maps, load };
}

function NewMap({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (v: boolean) => void;
}) {
  const { state } = useApp();
  const { navigate } = useRoute();
  const { run, busy } = useAction();
  const [name, setName] = useState("");
  const [picked, setPicked] = useState<string[]>([]);
  const strings = state.devices.filter((d) => d.kind === "twinkly");
  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title="New map"
      description="A map places the LEDs of several strings in one space, so effects can run across all of them as one."
    >
      <form
        className="space-y-4"
        onSubmit={async (e) => {
          e.preventDefault();
          const map = await run(() =>
            post<MapDetail>("/maps", { name, deviceIds: picked }),
          );
          if (map) {
            onOpenChange(false);
            setName("");
            setPicked([]);
            navigate(`/maps/${encodeURIComponent(map.id)}`);
          }
        }}
      >
        <Field label="Name">
          <Input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="Front yard"
            required
          />
        </Field>
        <div className="space-y-1.5">
          <span className="text-[13px] font-medium text-soft">Strings</span>
          {strings.length === 0 && (
            <p className="text-sm text-muted">
              Add a Twinkly string under Lights first.
            </p>
          )}
          <ul className="divide-y divide-line rounded-xl bg-raised ring-1 ring-line">
            {strings.map((d) => {
              const usable = d.enabled && d.ledCount > 0;
              return (
                <li
                  key={d.id}
                  className="flex items-center justify-between gap-3 px-3 py-2.5 text-sm"
                >
                  <span className="min-w-0">
                    <span className="block truncate font-medium">{d.name}</span>
                    <span className="block text-xs text-muted">
                      {!d.enabled
                        ? "Disabled"
                        : d.ledCount > 0
                          ? `${d.ledCount} LEDs`
                          : "Not read yet"}
                    </span>
                  </span>
                  <span className="flex items-center gap-2">
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={!usable}
                      onClick={() =>
                        void post(`/devices/${d.id}/identify`, {
                          flash: true,
                        }).catch(() => {})
                      }
                      aria-label={`Identify ${d.name}`}
                    >
                      Identify
                    </Button>
                    <Toggle
                      label={`Include ${d.name}`}
                      checked={picked.includes(d.id)}
                      disabled={!usable}
                      onChange={(on) =>
                        setPicked((p) =>
                          on ? [...p, d.id] : p.filter((id) => id !== d.id),
                        )
                      }
                    />
                  </span>
                </li>
              );
            })}
          </ul>
        </div>
        <Button
          type="submit"
          variant="primary"
          className="w-full"
          disabled={busy || !name.trim() || picked.length === 0}
        >
          Create map
        </Button>
      </form>
    </Dialog>
  );
}

/** How much of a map is known, in words. */
function progressText(m: Pick<MapSummary, "counts" | "ledCount" | "views">) {
  if (m.views === 0) return "Not scanned yet";
  if (m.counts.crossed === 0)
    return `${m.counts.flat} of ${m.ledCount} LEDs seen, flat until a second angle`;
  return `${m.counts.crossed} of ${m.ledCount} LEDs placed in space`;
}

export function MapsPage() {
  const { maps } = useMaps();
  const [adding, setAdding] = useState(false);
  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-end justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">Maps</h1>
          <p className="mt-1 max-w-xl text-sm text-muted">
            Scan several strings with your phone's camera to place every LED in
            one shared space. Effects then run across all of them as one
            picture.
          </p>
        </div>
        <Button variant="primary" onClick={() => setAdding(true)}>
          <Plus className="h-4 w-4" /> New map
        </Button>
      </div>
      {maps && maps.length === 0 && (
        <Card className="p-8 text-center text-sm text-muted">
          No maps yet. Make one for the strings you want to act as one.
        </Card>
      )}
      <div className="grid gap-4 sm:grid-cols-2">
        {maps?.map((m) => (
          <Link
            key={m.id}
            to={`/maps/${encodeURIComponent(m.id)}`}
            className="block"
          >
            <Card className="space-y-2 p-4 transition hover:ring-glow/40">
              <div className="flex items-center justify-between gap-3">
                <h3 className="truncate font-semibold">{m.name}</h3>
                {m.applied && <Badge tone="glow">In use</Badge>}
              </div>
              <p className="truncate text-sm text-muted">
                {m.devices.map((d) => d.name).join(", ")}
              </p>
              <p className="text-xs text-muted">
                {progressText(m)}
                {m.views > 0 &&
                  ` · ${m.views} ${m.views === 1 ? "angle" : "angles"}`}
              </p>
            </Card>
          </Link>
        ))}
      </div>
      <NewMap open={adding} onOpenChange={setAdding} />
    </div>
  );
}

function ViewRow({
  view,
  index,
  solved,
  onDelete,
  busy,
}: {
  view: MapView;
  index: number;
  solved: boolean;
  onDelete: () => void;
  busy: boolean;
}) {
  return (
    <li className="flex items-center justify-between gap-3 px-4 py-3 text-sm">
      <span className="flex min-w-0 items-center gap-3">
        <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-raised text-xs font-semibold ring-1 ring-line">
          {index + 1}
        </span>
        <span className="min-w-0">
          <span className="block">
            {view.seen} LEDs seen
            {view.position && `, ${view.agreed} agree with the map`}
          </span>
          <span className="block text-xs text-muted">
            {new Date(view.created * 1000).toLocaleString([], {
              dateStyle: "medium",
              timeStyle: "short",
            })}
          </span>
        </span>
      </span>
      <span className="flex shrink-0 items-center gap-2">
        {solved && !view.position && <Badge tone="warn">Not placed</Badge>}
        <Button
          variant="ghost"
          size="sm"
          disabled={busy}
          onClick={onDelete}
          aria-label={`Remove angle ${index + 1}`}
        >
          <Trash2 className="h-4 w-4" />
        </Button>
      </span>
    </li>
  );
}

export function MapPage({ id }: { id: string }) {
  const { navigate } = useRoute();
  const { run, busy } = useAction();
  const [map, setMap] = useState<MapDetail | null>(null);
  const [missing, setMissing] = useState(false);
  const [colorBy, setColorBy] = useState<"confidence" | "string">("confidence");
  const [showing, setShowing] = useState(false);
  const path = `/maps/${encodeURIComponent(id)}`;

  const load = useCallback(
    () =>
      api<MapDetail>(path)
        .then(setMap)
        .catch(() => setMissing(true)),
    [path],
  );
  useEffect(() => void load(), [load]);
  useOnChange(load);
  // The strings stop showing the map's confidence by themselves.
  useEffect(() => {
    if (!showing) return;
    const timer = setTimeout(() => setShowing(false), 120_000);
    return () => clearTimeout(timer);
  }, [showing]);

  if (missing)
    return (
      <div className="py-20 text-center text-sm text-muted">
        This map no longer exists. <Link to="/maps">Back to maps</Link>
      </div>
    );
  if (!map)
    return <div className="py-20 text-center text-sm text-muted">Loading…</div>;

  const solved = map.counts.crossed > 0;
  const rest = map.counts.between + map.counts.unknown;
  return (
    <div className="space-y-8">
      <div>
        <Link
          to="/maps"
          className="inline-flex items-center gap-1.5 text-sm text-muted hover:text-white"
        >
          <ArrowLeft className="h-4 w-4" /> Maps
        </Link>
        <h1 className="mt-2 text-2xl font-semibold tracking-tight">
          {map.name}
        </h1>
        <p className="mt-1 text-sm text-muted">
          {map.devices.map((d) => d.name).join(", ")} · {map.ledCount} LEDs
        </p>
      </div>

      {map.views.length > 0 && (
        <Section
          title="The map"
          action={
            <div className="flex gap-1">
              {(["confidence", "string"] as const).map((c) => (
                <Button
                  key={c}
                  size="sm"
                  variant={colorBy === c ? "subtle" : "ghost"}
                  aria-pressed={colorBy === c}
                  onClick={() => setColorBy(c)}
                >
                  {c === "confidence" ? "How sure" : "By string"}
                </Button>
              ))}
            </div>
          }
        >
          <Card className="space-y-3 p-3">
            <SpaceView
              leds={map.leds}
              strings={map.devices}
              views={map.views}
              colorBy={colorBy}
              className="h-80 sm:h-[26rem]"
            />
            {colorBy === "confidence" ? (
              <div className="flex items-center gap-3 px-1 text-xs text-muted">
                <span>A guess</span>
                <span
                  className="h-1.5 flex-1 rounded-full"
                  style={{
                    background:
                      "linear-gradient(to right, rgb(255,0,40), rgb(255,217,40), rgb(0,217,40))",
                  }}
                />
                <span>Pinned down</span>
              </div>
            ) : (
              <div className="flex flex-wrap gap-x-4 gap-y-1 px-1 text-xs text-muted">
                {map.devices.map((d, i) => (
                  <span key={d.deviceId} className="flex items-center gap-1.5">
                    <span
                      className="h-2.5 w-2.5 rounded-full"
                      style={{ background: stringColor(i) }}
                    />
                    {d.name}
                  </span>
                ))}
              </div>
            )}
            <p className="px-1 text-sm">
              {solved ? (
                <>
                  <strong>{map.counts.crossed}</strong> of {map.ledCount} LEDs
                  placed in space
                  {map.counts.ray > 0 &&
                    `, ${map.counts.ray} seen from one angle`}
                  {rest > 0 && `, ${rest} filled in from their neighbours`}.
                </>
              ) : (
                <>
                  <strong>{map.counts.flat}</strong> of {map.ledCount} LEDs
                  seen. One angle gives a flat picture; scan a second from a few
                  steps to the side to place the lights in space.
                </>
              )}
            </p>
            {solved && rest + map.counts.ray > 0 && (
              <p className="px-1 text-xs text-muted">
                Red and amber lights need another angle: scan from where you can
                see them, with some green ones in the picture too.
              </p>
            )}
            {solved && map.spanM !== null && (
              <p className="px-1 text-xs text-muted">
                The lights span {map.spanM.toFixed(1)} m, as measured by the
                phone app.
              </p>
            )}
            {solved && map.fieldOfView !== null && map.error !== null && (
              <p className="px-1 text-xs text-muted">
                The angles agree to within {(map.error * 1.92).toFixed(1)}{" "}
                pixels of a 1920 wide picture; the camera sees{" "}
                {Math.round(map.fieldOfView)}° across.
              </p>
            )}
          </Card>
        </Section>
      )}

      {map.problem && (
        <p className="rounded-xl bg-warn/10 px-4 py-3 text-sm text-warn">
          {map.problem}
        </p>
      )}

      <Section title="Angles">
        {map.views.length > 0 && (
          <Card>
            <ul className="divide-y divide-line">
              {map.views.map((v, i) => (
                <ViewRow
                  key={v.id}
                  view={v}
                  index={i}
                  solved={solved}
                  busy={busy}
                  onDelete={() =>
                    run(async () => {
                      setMap(
                        await del<MapDetail>(
                          `${path}/views/${encodeURIComponent(v.id)}`,
                        ),
                      );
                    })
                  }
                />
              ))}
            </ul>
          </Card>
        )}
        <Card className="flex items-start gap-3 p-4 text-sm text-muted">
          <Smartphone className="mt-0.5 h-4 w-4 shrink-0 text-accent" />
          <p>
            Scan angles in the Glimmer iPhone app using ARKit for 3D depth and
            real-world scale. New angles appear here automatically.
          </p>
        </Card>
      </Section>

      {map.views.length > 0 && (
        <Section title="On the lights">
          <Card className="divide-y divide-line">
            <label className="flex items-center justify-between gap-4 p-4 text-sm">
              <span>
                <span className="font-medium">Show how sure the map is</span>
                <span className="mt-0.5 block text-xs text-muted">
                  Every LED lights up red, amber or green for two minutes, so
                  you can see on the lights themselves where another angle would
                  help.
                </span>
              </span>
              <Toggle
                label="Show how sure the map is"
                checked={showing}
                disabled={busy}
                onChange={(on) =>
                  run(async () => {
                    await post(`${path}/quality`, { on });
                    setShowing(on);
                  })
                }
              />
            </label>
            <label className="flex items-center justify-between gap-4 p-4 text-sm">
              <span>
                <span className="font-medium">Use this map</span>
                <span className="mt-0.5 block text-xs text-muted">
                  Effects are drawn across all the map's strings as one picture,
                  in step. Lights whose positions are set to something else in
                  their settings keep those.
                </span>
              </span>
              <Toggle
                label="Use this map"
                checked={map.applied}
                disabled={busy}
                onChange={(applied) =>
                  run(async () => setMap(await put(path, { applied })))
                }
              />
            </label>
          </Card>
        </Section>
      )}

      <Section title="Map">
        <Card className="space-y-4 p-4">
          <Field label="Name">
            <Input
              key={map.name}
              defaultValue={map.name}
              onBlur={(e) => {
                const name = e.target.value.trim();
                if (name && name !== map.name)
                  run(async () => setMap(await put(path, { name })));
              }}
            />
          </Field>
          <Button
            variant="danger"
            disabled={busy}
            onClick={() => {
              if (!confirm(`Delete the map "${map.name}" and its angles?`))
                return;
              run(async () => {
                await del(path);
                navigate("/maps", { replace: true });
              });
            }}
          >
            <Trash2 className="h-4 w-4" /> Delete map
          </Button>
        </Card>
      </Section>
    </div>
  );
}

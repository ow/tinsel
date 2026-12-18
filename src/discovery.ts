import type { AppState, Device, DiscoveredDevice } from "./api";

export function discoveryModel(device: DiscoveredDevice) {
  if (device.product?.startsWith("Twinkly ")) return device.product;
  const code = (device.productCode ?? device.product)?.toUpperCase();
  switch (code) {
    case "PLUS":
    case "TWPLUS":
    case "TWPLUSCTRL23":
      return "Twinkly Plus";
    case "TW3R":
    case "TW3RD":
    case "TW3RS":
    case "TWKS":
    case "TW3RD140SPP":
    case "TW3RS200SPP":
      return "Twinkly Reindeer";
    default:
      return "Twinkly";
  }
}

export function discoveryName(device: DiscoveredDevice) {
  for (const name of [device.reportedName, device.name]) {
    const value = name?.trim();
    if (
      value &&
      value.toLowerCase() !== "twinkly" &&
      !value.toLowerCase().startsWith("twinkly_") &&
      value !== device.ip &&
      value !== device.productCode
    ) {
      return value;
    }
  }
  return discoveryModel(device);
}

const slug = (name: string) =>
  name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");

export type DiscoveryAddResult =
  | { ip: string; device: Device; warning?: string }
  | { ip: string; error: string };

/** Recheck membership before adding, and after any error that may have saved. */
export async function addDiscoveredDevices(
  selected: DiscoveredDevice[],
  readState: () => Promise<Pick<AppState, "devices" | "fixtures">>,
  add: (name: string, ip: string) => Promise<Device>,
  report: (result: DiscoveryAddResult) => void,
) {
  const state = await readState();
  let existing = new Map(state.devices.map((device) => [device.ip, device]));
  const reserved = new Set(
    [
      ...state.devices.flatMap(({ id, name }) => [id, name]),
      ...state.fixtures.map(({ fixture }) => fixture.name),
    ].map(slug),
  );

  for (const candidate of new Map(selected.map((d) => [d.ip, d])).values()) {
    const ip = candidate.ip;
    const saved = existing.get(ip);
    if (saved) {
      report({ ip, device: saved });
      continue;
    }
    const title = discoveryName(candidate);
    const base = slug(title) ? title : discoveryModel(candidate);
    let name = base;
    for (let i = 2; reserved.has(slug(name)); i++) name = `${base} ${i}`;
    reserved.add(slug(name));
    try {
      const device = await add(name, ip);
      existing.set(ip, device);
      report({ ip, device });
    } catch (error) {
      existing = new Map((await readState()).devices.map((d) => [d.ip, d]));
      const device = existing.get(ip);
      if (device) {
        report({ ip, device, warning: "Added, but the light didn’t respond." });
      } else {
        report({
          ip,
          error:
            error instanceof Error ? error.message : "Couldn’t add this light.",
        });
      }
    }
  }
}

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Device, DiscoveredDevice } from "./api.ts";
import {
  addDiscoveredDevices,
  discoveryName,
  discoveryModel,
  type DiscoveryAddResult,
} from "./discovery.ts";

function light(n: number, reportedName?: string): DiscoveredDevice {
  return {
    ip: `192.0.2.${n}`,
    name: `Twinkly_ABC${n}`,
    reportedName,
    productCode: "TWPLUSCTRL23",
    product: "TWPLUSCTRL23",
    leds: 1000,
  };
}

function saved(name: string, ip: string): Device {
  return { name, ip, id: name.toLowerCase().replaceAll(" ", "-") } as Device;
}

test("friendly names hide factory IDs and classify the Plus on old servers", () => {
  assert.equal(discoveryName(light(11, " Back Deck ")), "Back Deck");
  assert.equal(discoveryModel(light(11)), "Twinkly Plus");
  assert.equal(discoveryName(light(12, "Twinkly_ABC12")), "Twinkly Plus");
  const unknown = { ...light(13), product: "RAW", productCode: "RAW" };
  assert.equal(discoveryName(unknown), "Twinkly");
});

test("bulk addition skips existing or repeated IPs, handles colliding names and continues through failures", async () => {
  const devices = [saved("Back Deck", light(10).ip)];
  const results: DiscoveryAddResult[] = [];
  const requests: [string, string][] = [];
  await addDiscoveredDevices(
    [light(10), light(11, "Back Deck"), light(12), light(13), light(13)],
    async () => ({ devices: [...devices], fixtures: [] }),
    async (name, ip) => {
      requests.push([name, ip]);
      if (ip === light(12).ip) throw Error("Network unavailable");
      const d = saved(name, ip);
      devices.push(d);
      if (ip === light(11).ip)
        throw Error("Saved, but the string did not answer");
      return d;
    },
    (r) => results.push(r),
  );
  assert.deepEqual(requests, [
    ["Back Deck 2", light(11).ip],
    ["Twinkly Plus", light(12).ip],
    ["Twinkly Plus 2", light(13).ip],
  ]);
  assert.deepEqual(results, [
    { ip: light(10).ip, device: devices[0] },
    {
      ip: light(11).ip,
      device: devices[1],
      warning: "Added, but the light didn’t respond.",
    },
    { ip: light(12).ip, error: "Network unavailable" },
    { ip: light(13).ip, device: devices[2] },
  ]);
});

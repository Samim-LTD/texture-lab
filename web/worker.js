import init, { Optimizer } from './engine.js';

const MiB = 1024 * 1024;
let model,
  source,
  sample,
  local = false,
  recordings;
const ready = (async () => {
  const wasm = await fetch(new URL('./engine_bg.wasm', import.meta.url));
  // Static deployments never contact localhost or upload a user's file.
  local =
    location.origin === 'http://127.0.0.1:4174' &&
    wasm.headers.get('X-Texture-Lab') === 'vulkan-nvml';
  await init({ module_or_path: await wasm.arrayBuffer() });
})();

async function plan(bytes) {
  let warning;
  if (local) {
    try {
      const response = await fetch('/api/texture-lab', {
        method: 'POST',
        mode: 'same-origin',
        redirect: 'error',
        credentials: 'omit',
        headers: { 'Content-Type': 'application/octet-stream', 'X-Texture-Budget': String(bytes) },
        body: source,
        signal: AbortSignal.timeout(45000),
      });
      const report = await response.json();
      if (!response.ok || !report.gpu) throw Error(report.error || 'Missing driver reading');
      // Apply the measured plan verbatim to both the renderer and GLB writer.
      model.apply_levels(Uint8Array.from(report.rows, (row) => row.level));
      return { ...report, source: 'live' };
    } catch (e) {
      warning = 'Live reading unavailable. ' + e.message;
    }
  }
  if (sample) {
    recordings ??= fetch('./benchmarks.json')
      .then((r) => r.json())
      .then((models) => models[sample] || [])
      .catch(() => []);
    const run = (await recordings).find((r) => r.budget === bytes);
    if (run) {
      // The device may have used different levels to accommodate alignment.
      // Replay that exact plan and verify it on the current sample.
      try {
        model.apply_levels(Uint8Array.from(run.rows, (row) => row.level));
        const replay = JSON.parse(model.selection_report(bytes));
        if (
          run.original === replay.original &&
          run.used === replay.used &&
          Math.abs(replay.rmse - run.rmse) < 0.001 &&
          run.rows.every((row, i) => row.after === replay.rows[i].after)
        ) {
          return { ...replay, gpu: run.gpu, source: 'recorded', warning };
        }
      } catch {
        warning ??= 'The saved run did not match the current sample.';
      }
    }
  }
  const report = JSON.parse(model.plan(bytes));
  return { ...report, source: 'estimated', warning };
}

// Serialize driver reads and discard intermediate slider positions.
let nextPlan,
  measuring = false;
async function schedule(data) {
  nextPlan = data;
  if (measuring) return;
  measuring = true;
  try {
    while (nextPlan) {
      const { id, bytes } = nextPlan;
      nextPlan = null;
      try {
        const report = await plan(bytes);
        if (!nextPlan) postMessage({ type: 'plan', report, id });
      } catch (e) {
        if (!nextPlan) postMessage({ type: 'error', message: e.message, id, action: 'plan' });
      }
    }
  } finally {
    measuring = false;
  }
}

self.onmessage = async ({ data }) => {
  const { type, id } = data;
  try {
    await ready;
    if (type === 'open') {
      sample = data.sample;
      source = local ? data.file : null;
      model = new Optimizer(new Uint8Array(data.file));
      const [minimum, original] = model.limits();
      const defaultBudget = sample
        ? 16 * MiB
        : Math.min(
            original,
            Math.max(
              minimum,
              original > 5 * MiB ? Math.round(original / 5 / MiB) * MiB : Math.round(original / 5),
            ),
          );
      if (local) postMessage({ type: 'probing' });
      const report = await plan(defaultBudget);
      const thumbs = model.thumbnails();
      // Reuse the sample's recorded runs. Never attach sample scores to a file upload.
      const errors = recordings && Object.fromEntries(
        (await recordings).map((run) => [run.budget / MiB, run.rmse]),
      );
      postMessage({ type, report, thumbs, id, local, errors }, [thumbs.buffer]);
    } else if (type === 'plan') {
      await schedule(data);
    } else if (type === 'frame') {
      const { size, yaw, pitch, zoom } = data;
      const rgba = model.render(size, yaw, pitch, zoom);
      postMessage({ type, size, rgba, id }, [rgba.buffer]);
    } else if (type === 'export') {
      const file = model.glb();
      postMessage({ type, id, file }, [file.buffer]);
    }
  } catch (error) {
    postMessage({ type: 'error', message: error.message || String(error), id, action: type });
  }
};

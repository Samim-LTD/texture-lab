import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import init, { Optimizer } from './web/engine.js';

const asset = (name) => readFileSync(new URL('./web/' + name, import.meta.url));
await init({ module_or_path: asset('engine_bg.wasm') });
const MiB = 1024 * 1024;

test('browser engine supports varied budgets on Flight Helmet and reopens its own GLB', () => {
  assert.throws(() => new Optimizer(new Uint8Array(8)), /GLB/);
  const app = new Optimizer(asset('flight-helmet.glb'));
  const [minimum, original] = app.limits();
  assert.equal(app.thumbnails().length, 48 * 48 * 4 * 15);
  assert.throws(() => app.plan(minimum - 1), /below minimum/);
  for (const limit of [minimum, 4 * MiB, 8 * MiB, 16 * MiB, 32 * MiB, original]) {
    const result = JSON.parse(app.plan(limit));
    assert.ok(result.used <= limit);
    assert.equal(
      result.used,
      result.rows.reduce((sum, row) => sum + row.after, 0),
    );
    assert.ok(result.uniform_bytes <= result.used);
    assert.ok(Number.isFinite(result.rmse) && Number.isFinite(result.uniform_rmse));
    if (limit === original) assert.equal(result.rmse, 0);
    if (limit === 16 * MiB) {
      assert.equal(result.rmse.toFixed(2), '4.60');
      assert.equal(result.uniform_rmse.toFixed(2), '5.48');
      const reloaded = new Optimizer(app.glb());
      assert.equal(reloaded.limits()[1], result.used);
      const frames = app.render(128, -34, 9, 1);
      const bytes = 128 * 128 * 4;
      assert.equal(frames.length, 3 * bytes);
      assert.deepEqual(
        frames.slice(bytes, 2 * bytes),
        reloaded.render(128, -34, 9, 1).slice(0, bytes),
      );
      reloaded.free();
    }
  }
  app.free();
});

const library = JSON.parse(asset('benchmarks.json'));
for (const filename of ['camera-01.glb', 'classic-laptop.glb', 'flight-helmet.glb']) {
  test('browser reproduces every recorded GPU selection for ' + filename, () => {
    const app = new Optimizer(asset(filename));
    const runs = library[filename];
    assert.deepEqual(
      runs.map((run) => run.budget / MiB),
      [4, 8, 16, 32],
    );
    const n = runs[0].rows.length;
    assert.equal(app.thumbnails().length, 48 * 48 * 4 * n);
    assert.throws(() => app.apply_levels(new Uint8Array(n - 1)), /Invalid GPU/);
    assert.throws(() => app.apply_levels(new Uint8Array(n).fill(255)), /Invalid GPU/);
    for (const run of runs) {
      const levels = run.rows.map((row) => row.level);
      assert.ok(run.gpu.optimized.delta <= run.budget);
      for (const item of [run.gpu.original, run.gpu.optimized]) {
        assert.equal(item.before, item.released);
        assert.equal(item.loaded - item.before, item.delta);
        assert.ok(item.delta > 0);
        assert.equal(
          item.image_bytes.reduce((sum, bytes) => sum + bytes, 0),
          item.allocation,
        );
      }
      // Start from an unrelated selection before replaying the hardware plan.
      app.plan(run.original);
      app.apply_levels(Uint8Array.from(levels));
      const replay = JSON.parse(app.selection_report(run.budget));
      assert.equal(replay.triangles, run.triangles);
      assert.equal(replay.original, run.original);
      assert.deepEqual(replay.rows, run.rows);
      assert.ok(Math.abs(replay.rmse - run.rmse) < 0.001);
      assert.equal(replay.used, run.used);
      const reloaded = new Optimizer(app.glb());
      assert.equal(reloaded.limits()[1], run.used);
      reloaded.free();
    }
    app.free();
  });
}

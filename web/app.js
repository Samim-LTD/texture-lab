const $ = (selector) => document.querySelector(selector);
const stage = $('#stage'),
  scene = $('#scene'),
  slider = $('#slider'),
  amount = $('#amount');
const library = document.querySelectorAll('[data-sample]');
const MiB = 1024 * 1024;
const decimal = (value, digits = 2) => Number(value.toFixed(digits));
const memory = (bytes) =>
  bytes < MiB ? decimal(bytes / 1024, 1) + ' KiB' : decimal(bytes / MiB) + ' MiB';
const percent = (part, whole) => decimal(100 * (1 - part / whole), 1) + '%';
const fileName = (name) => name.replace(/\.glb$/i, '');
const dimensions = ([x, y]) => x + ' × ' + y;
const text = (selector, content) => {
  $(selector).textContent = content;
};
let current,
  report,
  job = 0,
  planning = false,
  debounce,
  pending,
  frameInFlight = false;
let queuedSize,
  viewId = 0,
  loadId = 0;
let camera, revealId, spinId, previousTime;
const motion = matchMedia('(prefers-reduced-motion: no-preference)');
const limits = (r) =>
  r.source === 'live'
    ? { original: r.gpu.original.delta, minimum: r.gpu.minimum }
    : { original: r.original, minimum: r.minimum };

function status(message) {
  text('#progress', message);
  $('#progress').hidden = !message;
}
function showError(message) {
  $('#error').hidden = false;
  text('#error span', message);
  $('#error').scrollIntoView({ block: 'nearest' });
}
function buttons() {
  const busy = !report || planning || !!pending;
  $('#report').disabled = $('#export').disabled = busy;
  $('#spin').disabled = !report || !!pending;
  $('#rerun').disabled = $('#device').disabled = busy;
  $('.usage').setAttribute('aria-busy', String(busy));
  for (const button of document.querySelectorAll('[data-cap]'))
    button.disabled = !report || !!pending;
  slider.disabled = amount.disabled =
    !report || !!pending || limits(report).minimum === limits(report).original;
}
function setBudget(bytes) {
  const { original, minimum } = limits(report);
  const value = Math.round(Math.max(minimum, Math.min(bytes, original)));
  // Round the control display only. The endpoints correspond to exact byte limits.
  amount.value = decimal(value / MiB, value < MiB ? 5 : 4);
  slider.value = value;
  for (const button of document.querySelectorAll('[data-cap]')) {
    button.setAttribute('aria-pressed', String(value === Number(button.dataset.cap) * MiB));
  }
  slider.setAttribute('aria-valuetext', memory(value));
  slider.style.setProperty('--fill', ((value - minimum) / (original - minimum || 1)) * 100 + '%');
  return value;
}
function budgetChanged(bytes, immediate) {
  if (!report || pending) return;
  const value = setBudget(bytes);
  const id = ++job;
  clearTimeout(debounce);
  planning = true;
  buttons();
  debounce = setTimeout(
    () => {
      status(current.local ? 'Measuring VRAM…' : 'Optimizing…');
      current.worker.postMessage({ type: 'plan', bytes: value, id });
    },
    immediate ? 0 : 140,
  );
}
slider.addEventListener('input', () => {
  const bytes = slider.valueAsNumber;
  const unit = limits(report).original > 10 * MiB ? MiB / 4 : 1024;
  budgetChanged(
    bytes === limits(report).original || bytes === limits(report).minimum
      ? bytes
      : Math.round(bytes / unit) * unit,
  );
});
slider.addEventListener('keydown', (e) => {
  const direction = { ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1 }[e.key];
  if (!direction || !report) return;
  e.preventDefault();
  const step = limits(report).original > 10 * MiB ? MiB / 4 : 1024;
  budgetChanged(slider.valueAsNumber + direction * step);
});
amount.addEventListener('change', () => {
  if (!Number.isFinite(amount.valueAsNumber)) {
    setBudget(report.budget);
    return;
  }
  const raw = amount.valueAsNumber;
  budgetChanged(raw >= Number(amount.max) ? limits(report).original : raw * MiB, true);
});
amount.addEventListener('keydown', (e) => {
  if (e.key === 'Enter') amount.blur();
});

function measurements(data) {
  const { source, gpu, warning } = data;
  const live = source === 'live';
  const original = gpu?.original.delta ?? data.original;
  const used = gpu?.optimized.delta ?? data.used;
  const name = gpu?.device.replace(/^NVIDIA GeForce /, '').replace(/ Laptop GPU$/, ' Laptop');
  $('#rerun').hidden = !current.local;
  $('#signal').hidden = false;
  $('#signal').dataset.source = source;
  text('#signal', { live: 'Live', recorded: 'Recorded', estimated: 'Estimate' }[source]);
  text('#device span', gpu ? name + ' · NVML' : 'RGBA8 with mipmaps');
  text(
    '#provenance',
    live
      ? 'Measured on this device using the local Vulkan helper.'
      : gpu
        ? 'Recorded on the sample model at this budget. This reading comes from the saved benchmark.'
        : 'Calculated from texture dimensions and mip levels. No GPU counter was available for this plan.',
  );
  text('#fallback', warning || '');
  $('#fallback').hidden = !warning;
  $('#raw').hidden = !gpu;
  text(
    '#logical',
    'The raw pixel data occupies ' +
      memory(data.original) +
      ' before and ' +
      memory(data.used) +
      ' after resizing, including all mip levels.',
  );
  if (gpu) {
    text('#hardware', gpu.device);
    text(
      '#driver',
      'Vulkan · NVIDIA driver ' +
        gpu.driver +
        ' · ' +
        gpu.attempts +
        (gpu.attempts === 1 ? ' pass' : ' passes'),
    );
    const body = $('#samples');
    body.replaceChildren();
    for (const [key, label] of [
      ['before', 'Before upload'],
      ['loaded', 'With textures'],
      ['released', 'After release'],
      ['delta', 'Texture VRAM'],
    ]) {
      const row = body.insertRow();
      row.insertCell().textContent = label;
      for (const reading of [gpu.original, gpu.optimized]) {
        row.insertCell().textContent = decimal(reading[key] / MiB, 5) + ' MiB';
      }
    }
  }
  text(
    '#breakdown',
    gpu
      ? 'Vulkan allocation per texture, before driver rounding.'
      : 'Estimated RGBA8 size per texture, including mipmaps.',
  );
  text('#original-size', memory(original));
  text('#optimized-size', memory(used));
  const [number, unit] = memory(used).split(' ');
  const suffix = document.createElement('span');
  suffix.textContent = unit;
  $('#used').replaceChildren(number + ' ', suffix);
  const saved = document.createElement('strong');
  saved.textContent = percent(used, original) + ' saved';
  $('#saved').replaceChildren(saved, ' from ' + memory(original));
}

function presetErrors(errors) {
  let available = false;
  for (const button of document.querySelectorAll('[data-cap]')) {
    const error = errors?.[button.dataset.cap];
    const value = Number.isFinite(error) ? error.toFixed(2) : '';
    button.querySelector('small').textContent = value;
    if (value) button.setAttribute('aria-description', 'Recorded RGB error ' + value);
    else button.removeAttribute('aria-description');
    if (value) available = true;
  }
  $('#legend').hidden = !available;
}

function display(data) {
  const first = !current.ready;
  report = data;
  const { original, minimum } = limits(data);
  const { used, budget, rmse, uniform_rmse: uniform, rows, gpu } = data;
  slider.min = minimum;
  slider.max = original;
  amount.min = minimum / MiB;
  amount.max = decimal(original / MiB, 6);
  setBudget(budget);
  text('#min', memory(minimum));
  text('#max', memory(original));
  const { sample } = current;
  const modelName = sample ? sample.querySelector('strong').textContent : fileName(current.name);
  text('#filename', modelName);
  $('#choose').setAttribute('aria-label', modelName + ' · Choose a free test model');
  stage.dataset.model = sample?.dataset.sample || '';
  $('#credit').hidden = !sample;
  $('#private').hidden = !!sample;
  if (sample) {
    $('#artist').href = sample.dataset.url;
    text('#artist span', sample.dataset.credit);
  }
  for (const button of library) button.setAttribute('aria-pressed', String(button === sample));
  text(
    '#details',
    [
      data.triangles.toLocaleString('en-US') + ' triangles',
      rows.length + (rows.length === 1 ? ' texture' : ' textures'),
    ].join('  ·  '),
  );
  $('#presets').hidden = !sample;
  measurements(data);
  if (motion.matches) {
    for (const selector of ['.metrics', '#used', '#saved']) {
      $(selector).animate(
        [
          { opacity: 0.45, transform: 'translateY(4px)' },
          { opacity: 1, transform: 'none' },
        ],
        { duration: 360, easing: 'ease-out' },
      );
    }
  }
  text('#score', rmse.toFixed(2));
  text('#baseline', uniform.toFixed(2));
  const delta = uniform ? decimal(100 * (1 - rmse / uniform), 1) : 0;
  let verdict = 'Same error';
  if (delta) verdict = Math.abs(delta) + '% ' + (delta > 0 ? 'lower' : 'higher') + ' error';
  if (!rmse && !uniform) verdict = 'No visible change in test views';
  if (rmse && !uniform) verdict = 'Uniform resize has zero error';
  text('#result', verdict + ' · 3 test views');
  text(
    '#match',
    'The quality test compares raw RGBA8 sizes of ' +
      memory(used) +
      ' for the optimized textures and ' +
      memory(data.uniform_bytes) +
      ' for the uniform resize. ' +
      data.validation_pixels.toLocaleString('en-US') +
      ' foreground pixels were compared per method.',
  );
  text('#total', rows.length);
  const body = $('#rows');
  body.replaceChildren();
  rows.forEach((r, i) => {
    const tr = body.insertRow();
    const material = tr.insertCell();
    if (current.thumbnails?.[i]) {
      const img = new Image();
      img.alt = '';
      img.src = current.thumbnails[i];
      material.append(img);
    }
    material.append(r.name.replace(/([a-z])([A-Z])/g, '$1 $2'));
    const sub = document.createElement('small');
    sub.textContent = r.kind;
    material.append(sub);
    const before = gpu?.original.image_bytes[i] ?? r.before;
    const after = gpu?.optimized.image_bytes[i] ?? r.after;
    if (first && motion.matches) tr.style.animationDelay = Math.min(i, 8) * 35 + 'ms';
    if (!first) tr.style.animation = 'none';
    for (const value of [
      r.kind,
      dimensions(r.from),
      dimensions(r.to),
      memory(after),
      percent(after, before),
    ]) {
      tr.insertCell().textContent = value;
    }
  });
  current.ready = true;
  planning = false;
  buttons();
  requestFrame();
}

function frameSize() {
  // A hidden canvas has zero height. Measure whichever view is on screen.
  const canvas = $({ original: '#original', heat: '#diff' }[stage.dataset.view] ?? '#optimized');
  const side = Math.min(scene.clientWidth, canvas.clientHeight);
  return Math.min(1100, Math.round(side * Math.max(1.5, devicePixelRatio)));
}
function requestFrame(size = frameSize()) {
  if (!current || !camera || !size) return;
  if (frameInFlight) {
    queuedSize = size;
    return;
  }
  frameInFlight = true;
  current.worker.postMessage({ type: 'frame', ...camera, size, id: ++viewId });
}
function paint({ rgba, size }) {
  const bytes = size * size * 4;
  ['#original', '#optimized', '#diff'].forEach((key, i) => {
    const canvas = $(key);
    if (canvas.width !== size) canvas.width = canvas.height = size;
    const pixels = new Uint8ClampedArray(rgba.buffer, i * bytes, bytes);
    canvas.getContext('2d').putImageData(new ImageData(pixels, size, size), 0, 0);
  });
  frameInFlight = false;
  if (!current.painted) {
    current.painted = true;
    const poster = $('#poster');
    if (motion.matches) {
      if (!poster.hidden && current.sample === library[0]) {
        poster.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 250 }).onfinish = () => {
          poster.hidden = true;
        };
      } else {
        poster.hidden = true;
        scene.animate([{ opacity: 0.2 }, { opacity: 1 }], { duration: 320, easing: 'ease-out' });
      }
      if (stage.dataset.view === 'split') reveal();
    } else {
      poster.hidden = true;
    }
  }
  if (!pending) stage.setAttribute('aria-busy', 'false');
  if (!planning && !pending) status('');
  if (queuedSize) {
    const next = queuedSize;
    queuedSize = 0;
    requestFrame(next);
  }
}

function download(blob, name) {
  const link = document.createElement('a');
  link.download = name;
  link.href = URL.createObjectURL(blob);
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 20000);
}

function thumbnails(bytes, rows) {
  const tile = document.createElement('canvas');
  tile.width = tile.height = 48;
  const stride = 48 * 48 * 4;
  return rows.map((_, i) => {
    const pixels = new Uint8ClampedArray(bytes.buffer, i * stride, stride);
    tile.getContext('2d').putImageData(new ImageData(pixels, 48, 48), 0, 0);
    return tile.toDataURL();
  });
}

function receive({ data }) {
  if (data.type === 'frame') paint(data);
  if (data.type === 'plan' && data.id === job) display(data.report);
  if (data.type === 'export') {
    download(
      new Blob([data.file], { type: 'model/gltf-binary' }),
      fileName(current.name) + '-optimized.glb',
    );
    buttons();
    status('');
  }
  if (data.type === 'error' && data.id === job) {
    planning = false;
    buttons();
    status('');
    showError(data.message);
  }
}
async function load(file, sample) {
  stopSpin();
  cancelAnimationFrame(revealId);
  if (current) window.scrollTo(0, 0);
  const id = ++loadId;
  $('#error').hidden = true;
  pending?.controller.abort();
  pending?.worker.terminate();
  const worker = new Worker('./worker.js?v=studio', { type: 'module' });
  const name = file ? file.name : sample.dataset.sample + '.glb';
  const controller = new AbortController();
  pending = { worker, sample, name, controller };
  stage.setAttribute('aria-busy', 'true');
  buttons();
  status(sample ? 'Opening ' + sample.querySelector('strong').textContent + '…' : 'Opening model…');
  const fail = (message) => {
    if (id !== loadId) return;
    worker.terminate();
    pending = null;
    stage.setAttribute('aria-busy', 'false');
    showError(message);
    status(current ? '' : 'Open a static GLB to try again');
    buttons();
  };
  worker.onerror = () => fail('Could not start the optimizer. Reload the page and retry.');
  worker.onmessage = ({ data }) => {
    if (id !== loadId) return;
    if (data.type === 'error') return fail(data.message);
    if (data.type === 'probing') {
      status('Uploading textures to the local GPU…');
      return;
    }
    if (data.type !== 'open') return;
    clearTimeout(debounce);
    job++;
    current?.worker.terminate();
    current = pending;
    pending = null;
    current.local = data.local;
    current.thumbnails = thumbnails(data.thumbs, data.report.rows);
    presetErrors(data.errors);
    current.worker.onmessage = receive;
    current.worker.onerror = () =>
      showError('Renderer stopped. Reopen a supported GLB to continue.');
    // The old frame and the new sample's numbers must never be shown together.
    for (const canvas of scene.querySelectorAll('canvas')) {
      canvas.getContext('2d').clearRect(0, 0, canvas.width, canvas.height);
    }
    frameInFlight = false;
    queuedSize = 0;
    resetView();
    display(data.report);
  };
  try {
    if (file && (!/\.glb$/i.test(file.name) || file.size > 64 * MiB))
      throw Error('Choose a self-contained .glb file up to 64 MiB.');
    const source = file || (await fetch('./' + name, { signal: controller.signal }));
    if (!file && !source.ok) throw Error('Sample unavailable. Try opening a GLB from your device.');
    const buffer = await source.arrayBuffer();
    if (id !== loadId) return;
    status('Analyzing six camera angles…');
    // Uploaded files never inherit saved readings, even if their names match.
    worker.postMessage({ type: 'open', sample: sample ? name : null, file: buffer }, [buffer]);
  } catch (e) {
    fail(e.message);
  }
}

function split(value) {
  const input = $('#wipe input');
  input.value = value;
  stage.style.setProperty('--position', input.value + '%');
}
// Reveal the comparison once. The first user interaction always takes over.
function reveal() {
  const start = performance.now();
  const tick = (time) => {
    const t = Math.min(1, Math.max(0, (time - start) / 1250));
    split(50 + 27 * Math.sin(2 * Math.PI * t) * (1 - t));
    if (t < 1) revealId = requestAnimationFrame(tick);
  };
  revealId = requestAnimationFrame(tick);
}
function stopSpin() {
  cancelAnimationFrame(spinId);
  spinId = previousTime = 0;
  $('#spin').setAttribute('aria-pressed', 'false');
  $('#spin use').setAttribute('href', '#play');
}
function turntable(time) {
  if (!previousTime) previousTime = time;
  if (!frameInFlight && time - previousTime >= 33 && !document.hidden) {
    camera.yaw = (camera.yaw + Math.min(100, time - previousTime) * 0.025) % 360;
    previousTime = time;
    requestFrame(460);
  }
  spinId = requestAnimationFrame(turntable);
}
$('#spin').onclick = () => {
  if (spinId) {
    stopSpin();
    requestFrame();
    return;
  }
  $('#spin').setAttribute('aria-pressed', 'true');
  $('#spin use').setAttribute('href', '#pause');
  spinId = requestAnimationFrame(turntable);
};
function cancelReveal() {
  cancelAnimationFrame(revealId);
}
stage.addEventListener('pointerdown', cancelReveal);
stage.addEventListener('keydown', cancelReveal);
scene.addEventListener('pointerdown', stopSpin);
scene.addEventListener('keydown', stopSpin);
motion.addEventListener('change', () => {
  cancelReveal();
  stopSpin();
  requestFrame();
});
function resetView() {
  stopSpin();
  cancelReveal();
  const pose = current.sample?.dataset;
  camera = { yaw: Number(pose?.yaw ?? 25), pitch: Number(pose?.pitch ?? 9), zoom: 1 };
  text('#zoom', '100%');
  split(50);
}
function zoomBy(delta) {
  camera.zoom = Math.max(0.5, Math.min(5, camera.zoom + delta));
  text('#zoom', Math.round(camera.zoom * 100) + '%');
  requestFrame();
}
function setPitch(degrees) {
  camera.pitch = Math.max(-89, Math.min(89, degrees));
}
function drag(element, start, move, finish) {
  let active;
  element.addEventListener('pointerdown', (e) => {
    if (!current || pending || active || e.button || !e.isPrimary) return;
    e.preventDefault();
    element.setPointerCapture(e.pointerId);
    active = { pointerId: e.pointerId, origin: start(e) };
  });
  element.addEventListener('pointermove', (e) => {
    // Touch pointers can receive implicit capture even when we ignored pointerdown.
    if (active?.pointerId !== e.pointerId || !element.hasPointerCapture(e.pointerId)) return;
    move(e, active.origin);
  });
  function end(e) {
    if (active?.pointerId !== e.pointerId) return;
    active = undefined;
    finish();
  }
  element.addEventListener('pointercancel', end);
  element.addEventListener('lostpointercapture', end);
}
drag(
  scene,
  (e) => ({ x: e.clientX, y: e.clientY, ...camera }),
  (e, d) => {
    camera.yaw = d.yaw + (e.clientX - d.x) * 0.45;
    // Positive pitch moves the front of the model down with the pointer.
    setPitch(d.pitch + (e.clientY - d.y) * 0.4);
    requestFrame(380);
  },
  () => requestFrame(),
);
const wipe = $('#wipe input');
drag(
  wipe,
  () => stage.getBoundingClientRect(),
  (e, rect) => split((100 * (e.clientX - rect.left)) / rect.width),
  () => {},
);
wipe.addEventListener('input', () => split(wipe.value));
scene.addEventListener('keydown', (e) => {
  if (!current) return;
  switch (e.key) {
    case 'ArrowLeft':
      camera.yaw -= 10;
      break;
    case 'ArrowRight':
      camera.yaw += 10;
      break;
    case 'ArrowUp':
      setPitch(camera.pitch - 10);
      break;
    case 'ArrowDown':
      setPitch(camera.pitch + 10);
      break;
    case 'Home':
      resetView();
      break;
    case '+':
    case '=':
      zoomBy(0.25);
      break;
    case '-':
      zoomBy(-0.25);
      break;
    default:
      return;
  }
  e.preventDefault();
  requestFrame();
});
$('#minus').onclick = () => current && zoomBy(-0.25);
$('#plus').onclick = () => current && zoomBy(0.25);
$('#reset').onclick = () => {
  if (current) {
    resetView();
    requestFrame();
  }
};
$('#full').hidden = !document.fullscreenEnabled;
$('#full').onclick = () =>
  document.fullscreenElement ? document.exitFullscreen() : stage.requestFullscreen();
new ResizeObserver(() => requestFrame()).observe(scene);
for (const b of document.querySelectorAll('[data-mode]')) {
  b.onclick = () => {
    if (stage.dataset.view === b.dataset.mode) return;
    cancelReveal();
    stage.dataset.view = b.dataset.mode;
    if (motion.matches && stage.dataset.view === 'split' && wipe.valueAsNumber === 50) reveal();
    if (motion.matches)
      scene.animate([{ opacity: 0.55 }, { opacity: 1 }], { duration: 260, easing: 'ease-out' });
    document
      .querySelectorAll('[data-mode]')
      .forEach((t) => t.setAttribute('aria-pressed', String(t === b)));
  };
}
for (const button of document.querySelectorAll('[data-cap]')) {
  button.onclick = () => budgetChanged(Number(button.dataset.cap) * MiB, true);
}
$('#device').onclick = () => $('#readings').showModal();
$('#readings button').onclick = () => $('#readings').close();
$('#rerun').onclick = () => budgetChanged(report.budget, true);
$('#method').onclick = () => $('#about').showModal();
$('#about button').onclick = () => $('#about').close();
$('#error button').onclick = () => {
  $('#error').hidden = true;
};
$('#open').onclick = () => $('#file').click();
$('#choose').onclick = () => $('#models').showModal();
$('#models .bare').onclick = () => $('#models').close();
for (const sample of library) {
  sample.onclick = () => {
    $('#models').close();
    if ((pending || current)?.sample !== sample) load(null, sample);
  };
}
$('#file').onchange = (e) => {
  const file = e.target.files[0];
  if (file) load(file);
  e.target.value = '';
};
window.addEventListener('dragover', (e) => {
  if (e.dataTransfer.types.includes('Files')) {
    e.preventDefault();
    $('#drop').hidden = false;
  }
});
window.addEventListener('dragleave', (e) => {
  if (!e.relatedTarget) $('#drop').hidden = true;
});
window.addEventListener('drop', (e) => {
  e.preventDefault();
  $('#drop').hidden = true;
  if (e.dataTransfer.files[0]) load(e.dataTransfer.files[0]);
});
$('#export').onclick = () => {
  $('#export').disabled = true;
  status('Encoding GLB…');
  current.worker.postMessage({ type: 'export', id: job });
};
$('#report').onclick = () =>
  download(
    new Blob(
      [
        JSON.stringify(
          {
            file: current.name,
            memory:
              'bytes, raw RGBA8 with mipmaps. gpu.*.delta gives process VRAM changes when available.',
            error: 'RGB RMSE (0–255)',
            ...report,
          },
          null,
          2,
        ),
      ],
      { type: 'application/json' },
    ),
    fileName(current.name) + '-report.json',
  );
load(null, library[0]);

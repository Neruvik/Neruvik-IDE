// The API scripts see. It runs once per script inside the sandbox, before the script
// itself, and gets the native functions of the worker as `host` and the data as `job`.
// It has no way to reach anything the worker did not hand over.
(function (host, job) {
  'use strict';
  const g = globalThis;
  const text = (value) => {
    if (typeof value === 'string') return value;
    if (value === undefined) return 'undefined';
    if (value !== null && typeof value === 'object') {
      try { return JSON.stringify(value); } catch (_) { return String(value); }
    }
    return String(value);
  };
  const out = {
    variables: { set: {}, cleared: [], cleared_all: false },
    globals: { set: {}, cleared: [], cleared_all: false },
    tests: [],
  };

  const where = (stack) => {
    for (const line of String(stack || '').split('\n')) {
      if (line.includes('<neruvik>')) continue;
      const found = /\(?([^\s()]+?):(\d+)(?::(\d+))?\)?\s*$/.exec(line);
      if (found) return { file: found[1], line: Number(found[2]), column: found[3] ? Number(found[3]) : null };
    }
    return {};
  };

  const store = (initial, changes) => {
    const values = new Map(Object.entries(initial));
    return {
      get: (name) => (values.has(String(name)) ? values.get(String(name)) : null),
      set: (name, value) => {
        const key = String(name);
        const stored = text(value);
        values.set(key, stored);
        changes.set[key] = stored;
        const at = changes.cleared.indexOf(key);
        if (at >= 0) changes.cleared.splice(at, 1);
      },
      clear: (name) => {
        const key = String(name);
        values.delete(key);
        delete changes.set[key];
        if (!changes.cleared.includes(key)) changes.cleared.push(key);
      },
      clearAll: () => {
        values.clear();
        changes.set = {};
        changes.cleared = [];
        changes.cleared_all = true;
      },
      isEmpty: () => values.size === 0,
    };
  };

  const pendingTests = [];
  const show = (args) => args.map(text).join(' ');
  const client = {
    global: store(job.globals, out.globals),
    log: (...args) => host.log('log', show(args)),
    sleep: (ms) => host.sleep(Math.max(0, Number(ms) || 0)),
    test: (name, body) => {
      const started = host.now();
      const result = { name: text(name), passed: true };
      try {
        if (typeof body !== 'function') throw new TypeError('client.test needs a function');
        const returned = body();
        if (returned !== null && typeof returned === 'object' && typeof returned.then === 'function') {
          // An async body passes only when its promise does.
          pendingTests.push(Promise.resolve(returned).then(() => finish(), (error) => { fail(error); finish(); }));
        }
      } catch (error) {
        fail(error);
      }
      function fail(error) {
        result.passed = false;
        const e = error !== null && typeof error === 'object' ? error : { message: text(error) };
        if (e.neruvikAssertion && !e.custom) result.assertion = e.neruvikAssertion;
        else result.message = e.neruvikAssertion ? e.message : (e.name ? e.name + ': ' : '') + (e.message === undefined ? text(error) : e.message);
        Object.assign(result, where(e.stack));
      }
      function finish() { result.elapsed_ms = Math.round(host.now() - started); }
      finish();
      out.tests.push(result);
    },
    assert: (condition, message) => {
      if (condition) return;
      const shown = condition === '' ? '""' : text(condition);
      const error = new Error(
        message !== undefined ? text(message)
          : typeof condition === 'boolean' ? 'Assertion failed' : 'Expected a value, got ' + shown);
      error.name = 'AssertionError';
      error.custom = message !== undefined;
      error.neruvikAssertion = typeof condition === 'boolean' ? 'False' : { Missing: shown };
      throw error;
    },
  };
  g.client = client;
  g.request = { variables: store(job.variables, out.variables), iteration: job.iteration || null };

  if (job.response) {
    const raw = job.response;
    const all = raw.headers;
    const header = (name) => all.filter(([key]) => key.toLowerCase() === String(name).toLowerCase()).map(([, value]) => value);
    const type = header('content-type')[0] || '';
    let body = raw.body;
    if (raw.stream) {
      // A stream is handed over when it has ended: its lines and events are all here, and
      // the callbacks are called for each of them in the order they arrived.
      const each = (items) => (callback) => {
        if (typeof callback !== 'function') throw new TypeError('the handler needs a function');
        let open = true;
        const unsubscribe = () => { open = false; };
        for (const item of items) {
          if (!open) break;
          callback(item, unsubscribe);
        }
      };
      const events = raw.stream.events.map((e) => ({ event: e.event, data: e.data, id: e.id, json: () => JSON.parse(e.data) }));
      body = {
        text: raw.body,
        lines: raw.stream.lines,
        events,
        onEachLine: each(raw.stream.lines),
        onEachEvent: each(events),
        toString: () => raw.body,
      };
    } else if (/json/i.test(type) || /^\s*[{[]/.test(raw.body)) {
      try { body = JSON.parse(raw.body); } catch (_) { /* not JSON after all: keep the text */ }
    }
    const [mime, ...parameters] = type.split(';').map((part) => part.trim());
    const charset = parameters.map((part) => /^charset=(.*)$/i.exec(part)).find(Boolean);
    g.response = {
      status: raw.status,
      body,
      headers: {
        valueOf: (name) => { const values = header(name); return values.length ? values[0] : null; },
        valuesOf: (name) => header(name),
        names: () => [...new Set(all.map(([key]) => key))],
      },
      contentType: { mimeType: mime || null, charset: charset ? charset[1].replace(/"/g, '') : null },
    };
  }

  const dynamic = (name) => Object.defineProperty(g, name, { get: () => host.dynamic(name), configurable: true });
  ['$uuid', '$timestamp', '$isoTimestamp', '$randomInt'].forEach(dynamic);
  g.$random = {
    get uuid() { return host.dynamic('$random.uuid'); },
    integer: (from, to) => Number(host.dynamic('$random.integer(' + Number(from) + ', ' + Number(to) + ')')),
  };
  g.$env = new Proxy(Object.freeze({ ...job.environment }), {
    get: (target, name) => {
      if (typeof name !== 'string') return undefined;
      return Object.prototype.hasOwnProperty.call(target, name) ? target[name] : undefined;
    },
  });

  const digest = (algorithm) => (data, encoding) => host.sha(algorithm, text(data), encoding || 'hex');
  const mac = (algorithm) => (key, data, encoding) => host.hmac(algorithm, text(key), text(data), encoding || 'hex');
  const algorithms = ['md5', 'sha1', 'sha256', 'sha384', 'sha512'];
  g.crypto = {
    hmac: Object.fromEntries(algorithms.map((name) => [name, mac(name)])),
    base64: { encode: (data) => host.base64('encode', text(data)), decode: (data) => host.base64('decode', text(data)) },
    randomUUID: () => host.dynamic('$uuid'),
  };
  algorithms.forEach((name) => { g.crypto[name] = digest(name); });
  g.jsonPath = (object, path) => {
    const found = host.jsonpath(typeof object === 'string' ? object : JSON.stringify(object), text(path));
    return found === null || found === undefined ? undefined : JSON.parse(found);
  };
  g.xpath = (xml, expression) => JSON.parse(host.xpath(text(xml), text(expression)));

  const timers = [];
  let sequence = 0;
  let now = 0;
  g.setTimeout = (callback, delay, ...args) => {
    const id = ++sequence;
    timers.push({ id, at: now + Math.max(0, Number(delay) || 0), callback, args });
    return id;
  };
  g.clearTimeout = (id) => {
    const at = timers.findIndex((timer) => timer.id === id);
    if (at >= 0) timers.splice(at, 1);
  };
  const printer = (level) => (...args) => host.log(level, show(args));
  g.console = { log: printer('log'), info: printer('log'), debug: printer('log'), warn: printer('warn'), error: printer('error') };

  return {
    // Runs the next timer, waiting for it; false when none is left.
    timer: () => {
      if (!timers.length) return false;
      timers.sort((a, b) => a.at - b.at || a.id - b.id);
      const timer = timers.shift();
      if (timer.at > now) { host.sleep(timer.at - now); now = timer.at; }
      timer.callback(...timer.args);
      return true;
    },
    // Settles once every async test body has; the tests list is complete after it.
    drain: () => Promise.all(pendingTests.splice(0)),
    output: () => JSON.stringify(out),
  };
});

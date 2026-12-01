const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
const sleep = (ms) => new Promise((r) => setTimeout(r, reduced ? 0 : ms));
const $ = (s) => document.querySelector(s);

function visible(el, cb) {
  const io = new IntersectionObserver((entries) => {
    entries.forEach((e) => { if (e.isIntersecting) { io.disconnect(); cb(); } });
  }, { threshold: 0.35 });
  io.observe(el);
}

const kw = (t) => `<span class="kw">${t}</span>`;
const fn = (t) => `<span class="fn">${t}</span>`;
const ty = (t) => `<span class="ty">${t}</span>`;
const v = (t) => `<span class="var">${t}</span>`;
const str = (t) => `<span class="str">${t}</span>`;
const com = (t) => `<span class="com">${t}</span>`;

const BUGGY = `    ${kw("for")} attempt ${kw("in")} <span class="num">0</span>..=${v("MAX_ATTEMPTS")} {`;
const FIXED = `    ${kw("for")} attempt ${kw("in")} <span class="num">1</span>..=${v("MAX_ATTEMPTS")} {`;
const CODE = [
  `${kw("use")} ${kw("crate")}::{agent, execution};`,
  ``,
  `${kw("const")} ${v("MAX_ATTEMPTS")}: ${ty("usize")} = <span class="num">3</span>;`,
  ``,
  `${kw("pub fn")} ${fn("run_and_fix")}(app: &amp;${kw("mut")} ${ty("App")}, cfg: &amp;${ty("RunConfig")}) -&gt; ${ty("Result")}&lt;()&gt; {`,
  BUGGY,
  `        ${kw("let")} out = execution::${fn("run")}(cfg, &amp;app.env)?;`,
  `        ${kw("if")} out.${fn("success")}() {`,
  `            app.status = ${v("format!")}(${str(t("code.status"))});`,
  `            ${kw("return")} ${ty("Ok")}(());`,
  `        }`,
  `        ${com(t("code.comment"))}`,
  `        agent::${fn("fix")}(app.engine, &amp;out, ${ty("Access")}::${ty("Edit")})?;`,
  `    }`,
  `    ${ty("Err")}(${ty("Error")}::${ty("GaveUp")}(${v("MAX_ATTEMPTS")}))`,
  `}`,
];

const code = $("#hero-code");
code.innerHTML = CODE.map((l) => `<span class="l">${l || " "}</span>`).join("");
const lines = code.querySelectorAll(".l");
const msgs = $("#agent-msgs");
const status = $("#status-run");

function say(html, cls = "") {
  const m = document.createElement("div");
  m.className = `msg ${cls}`;
  m.innerHTML = html;
  msgs.append(m);
  while (msgs.children.length > 4) msgs.firstElementChild.remove();
}
function setStatus(text, cls = "") { status.textContent = text; status.className = cls; }

async function heroLoop() {
  for (;;) {
    msgs.innerHTML = "";
    lines[5].innerHTML = BUGGY;
    lines.forEach((l) => l.classList.remove("cur"));
    setStatus(t("ui.ready"));
    await sleep(900);
    say(t("hero.ask"), "me");
    setStatus(t("hero.running"), "busy");
    await sleep(1600);
    say(t("hero.fail"), "err");
    setStatus(t("hero.failStatus"), "err");
    await sleep(1400);
    lines[5].classList.add("cur");
    say(t("hero.explain"));
    await sleep(1300);
    lines[5].innerHTML = FIXED;
    setStatus(t("hero.retry"), "busy");
    await sleep(1700);
    say(t("hero.ok"), "ok");
    setStatus(t("hero.okStatus"), "ok");
    if (reduced) return;
    await sleep(4500);
  }
}
heroLoop();

const win = $(".window");
const flatten = () => win.classList.toggle("flat", scrollY > 40);
addEventListener("scroll", flatten, { passive: true });
flatten();

const PALETTE = t("pal");
async function paletteLoop() {
  const typed = $("#pal-typed");
  const list = $("#pal-list");
  for (let i = 0; ; i = (i + 1) % PALETTE.length) {
    const { q, items } = PALETTE[i];
    typed.textContent = "";
    list.innerHTML = "";
    for (const ch of q) { typed.textContent += ch; await sleep(70 + Math.random() * 60); }
    await sleep(200);
    items.forEach(([name, hint], n) => {
      const li = document.createElement("li");
      li.innerHTML = `${name}<span>${hint}</span>`;
      li.style.animationDelay = `${n * 60}ms`;
      list.append(li);
    });
    const lis = list.children;
    for (let s = 0; s < lis.length; s++) {
      [...lis].forEach((l, k) => l.classList.toggle("on", k === s));
      await sleep(550);
    }
    if (reduced) return;
    await sleep(1400);
  }
}
visible($(".palette"), paletteLoop);

const TERM = [
  [0, '<span class="dim">$ cargo test</span>'],
  [0, "running 24 tests"],
  [1, '<span class="err">test runs::attempts_limit ... FAILED</span>'],
  [1, '<span class="err">  left: 4, right: 3</span>'],
  [1, ""],
  [2, `<span class="busy">${t("term.edit")}</span>`],
  [2, '<span class="dim">  - for attempt in 0..=MAX_ATTEMPTS {</span>'],
  [2, '<span class="ok">  + for attempt in 1..=MAX_ATTEMPTS {</span>'],
  [2, ""],
  [3, `<span class="dim">${t("term.retry")}</span>`],
  [3, "running 24 tests"],
  [3, '<span class="ok">test result: ok. 24 passed; 0 failed</span>'],
  [3, `<span class="ok">${t("term.ok")}</span>`],
];
async function aiLoop() {
  const term = $("#loop-term");
  const steps = document.querySelectorAll(".step");
  for (;;) {
    term.innerHTML = "";
    let step = -1;
    for (const [s, line] of TERM) {
      if (s !== step) {
        step = s;
        steps.forEach((el, k) => el.classList.toggle("on", k === s));
        await sleep(500);
      }
      term.innerHTML += line + "\n";
      await sleep(260);
    }
    if (reduced) return;
    await sleep(3500);
  }
}
visible($(".loop"), aiLoop);

async function tasksLoop() {
  const items = document.querySelectorAll("#tasks li");
  for (;;) {
    items.forEach((li) => (li.className = ""));
    await sleep(800);
    for (const li of items) {
      li.className = "busy";
      await sleep(1300);
      li.className = "done";
      await sleep(300);
    }
    if (reduced) return;
    await sleep(3000);
  }
}
visible($("#tasks"), tasksLoop);

const io = new IntersectionObserver((entries) => {
  entries.forEach((e) => { if (e.isIntersecting) { e.target.classList.add("in"); io.unobserve(e.target); } });
}, { threshold: 0.12 });
document.querySelectorAll(".reveal").forEach((el, i) => {
  el.style.transitionDelay = `${(i % 4) * 70}ms`;
  io.observe(el);
});

document.querySelectorAll(".card").forEach((card) => {
  card.addEventListener("pointermove", (e) => {
    const r = card.getBoundingClientRect();
    card.style.setProperty("--mx", `${e.clientX - r.left}px`);
    card.style.setProperty("--my", `${e.clientY - r.top}px`);
  });
});

const platform = (navigator.userAgentData?.platform || navigator.platform || "").toLowerCase();
const os = platform.includes("mac") ? "mac" : platform.includes("win") ? "win" : platform.includes("linux") ? "linux" : null;

function showOs(name) {
  document.querySelectorAll("[data-os-tab]").forEach((b) => {
    b.classList.toggle("on", b.dataset.osTab === name);
    b.setAttribute("aria-selected", String(b.dataset.osTab === name));
  });
  document.querySelectorAll("[data-os-panel]").forEach((p) => (p.hidden = p.dataset.osPanel !== name));
}
document.querySelectorAll("[data-os-tab]").forEach((b) => b.addEventListener("click", () => showOs(b.dataset.osTab)));
if (os) $("[data-os]").textContent = t(`os.${os}`);
showOs(os || "mac");

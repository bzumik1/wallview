"use strict";

const stage = document.getElementById("stage");
const text = document.getElementById("text");
const roundEl = document.getElementById("round");
const stepEl = document.getElementById("step");

let rounds = 0;
let round = 0;
let label = "";
let result = null;

async function api(path, body) {
	const r = await fetch(path, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body || {}) });
	return r.json();
}

function say(s) { text.textContent = s; }
function clear() { stage.innerHTML = ""; }
function wait(ms) { return new Promise((r) => setTimeout(r, ms)); }

function canvas() {
	const c = document.createElement("canvas");
	stage.appendChild(c);
	const r = c.getBoundingClientRect();
	const dpr = window.devicePixelRatio || 1;
	c.width = Math.round(r.width * dpr);
	c.height = Math.round(r.height * dpr);
	const g = c.getContext("2d");
	g.scale(dpr, dpr);
	return { c, g, w: r.width, h: r.height };
}

function recorder(el) {
	const events = [];
	const push = (type, e) => {
		const list = type === "move" && e.getCoalescedEvents ? e.getCoalescedEvents() : [e];
		for (const p of (list.length ? list : [e])) events.push([type, +p.timeStamp.toFixed(2), +p.clientX.toFixed(2), +p.clientY.toFixed(2)]);
	};
	el.addEventListener("pointerdown", (e) => { el.setPointerCapture(e.pointerId); push("down", e); });
	el.addEventListener("pointermove", (e) => push("move", e));
	el.addEventListener("pointerup", (e) => push("up", e));
	el.addEventListener("pointercancel", (e) => push("cancel", e));
	return events;
}

function button(label, onClick, parent) {
	const b = document.createElement("button");
	b.textContent = label;
	b.addEventListener("click", onClick);
	(parent || stage).appendChild(b);
	return b;
}

async function task(name, phase) { await api("/api/task", { round, task: name, phase }); }

function stillTask() {
	return new Promise((resolve) => {
		say("Polož prst doprostřed kroužku a drž ho 3 sekundy úplně v klidu.");
		const { c, g, w, h } = canvas();
		const cx = w / 2, cy = h / 2;
		const draw = (p) => {
			g.clearRect(0, 0, w, h);
			g.strokeStyle = "#4aa3ff"; g.lineWidth = 3;
			g.beginPath(); g.arc(cx, cy, 30, 0, 7); g.stroke();
			g.fillStyle = "#ffc94d"; g.beginPath(); g.arc(cx, cy, 4, 0, 7); g.fill();
			if (p) { g.fillStyle = "#ffffff"; g.fillRect(p[0] - 1, p[1] - 1, 2, 2); }
		};
		draw();
		const ev = recorder(c);
		let timer = null;
		c.addEventListener("pointerdown", () => { timer = setTimeout(() => { say("Hotovo, pusť."); }, 3000); });
		c.addEventListener("pointermove", (e) => draw([e.clientX, e.clientY]));
		c.addEventListener("pointerup", () => {
			const downs = ev.filter((x) => x[0] === "down").length;
			if (timer && ev.length && ev[ev.length - 1][1] - ev.find((x) => x[0] === "down")[1] >= 2900) { clearTimeout(timer); resolve({ events: ev, downs }); }
			else { clearTimeout(timer); say("Ještě jednou: drž prst 3 sekundy, pak pusť."); }
		});
	});
}

function smallMoveTask(repeat) {
	return new Promise((resolve) => {
		const tries = [];
		const next = () => {
			if (tries.length === repeat) return resolve({ tries });
			say(`Malý posun ${tries.length + 1}/${repeat}: chyť žlutou tečku a pomalu ji přetáhni na modrou čáru, pak pusť.`);
			clear();
			const { c, g, w, h } = canvas();
			const dir = tries.length % 2 ? -1 : 1;
			const x0 = w / 2 - dir * 20, y0 = h / 2, tx = w / 2 + dir * 20;
			let pos = [x0, y0], grab = null;
			const path = [];
			const draw = () => {
				g.clearRect(0, 0, w, h);
				g.strokeStyle = "#4aa3ff"; g.lineWidth = 2;
				g.beginPath(); g.moveTo(tx, y0 - 30); g.lineTo(tx, y0 + 30); g.stroke();
				g.strokeStyle = "rgba(255,255,255,.35)"; g.lineWidth = 1;
				g.beginPath(); path.forEach((p, i) => (i ? g.lineTo(p[0], p[1]) : g.moveTo(p[0], p[1]))); g.stroke();
				g.fillStyle = "#ffc94d"; g.beginPath(); g.arc(pos[0], pos[1], 8, 0, 7); g.fill();
			};
			draw();
			const ev = recorder(c);
			c.addEventListener("pointerdown", (e) => { grab = [e.clientX - pos[0], e.clientY - pos[1]]; });
			c.addEventListener("pointermove", (e) => {
				if (!grab) return;
				pos = [e.clientX - grab[0], e.clientY - grab[1]];
				path.push(pos.slice());
				draw();
			});
			c.addEventListener("pointerup", () => {
				if (!grab) return;
				grab = null;
				tries.push({ target: tx - x0, end: pos[0] - x0, endY: pos[1] - y0, events: ev.slice() });
				setTimeout(next, 400);
			});
		};
		next();
	});
}

function circlesTask(seconds) {
	return new Promise((resolve) => {
		say(`Kresli prstem malé pomalé kroužky uvnitř modrého kruhu, ${seconds} s. Nepouštěj.`);
		const { c, g, w, h } = canvas();
		const cx = w / 2, cy = h / 2;
		g.strokeStyle = "#4aa3ff"; g.lineWidth = 2; g.beginPath(); g.arc(cx, cy, 28, 0, 7); g.stroke();
		const ev = recorder(c);
		let last = null, started = null;
		c.addEventListener("pointerdown", (e) => {
			last = [e.clientX, e.clientY];
			if (!started) { started = performance.now(); setTimeout(() => { say("Hotovo, pusť."); done = true; }, seconds * 1000); }
		});
		let done = false;
		c.addEventListener("pointermove", (e) => {
			if (!last) return;
			g.strokeStyle = "#ffc94d"; g.lineWidth = 2;
			g.beginPath(); g.moveTo(last[0], last[1]); g.lineTo(e.clientX, e.clientY); g.stroke();
			last = [e.clientX, e.clientY];
		});
		c.addEventListener("pointerup", () => { last = null; if (done) resolve({ events: ev }); });
	});
}

function sliderTask(targets) {
	return new Promise((resolve) => {
		const tries = [];
		const next = () => {
			if (tries.length === targets.length) return resolve({ tries });
			const target = targets[tries.length];
			say(`Nastav posuvník přesně na ${target} % (může být víc doteků), pak ťukni na Hotovo.`);
			clear();
			const val = document.createElement("div"); val.id = "sval"; stage.appendChild(val);
			const s = document.createElement("div"); s.id = "slider"; s.innerHTML = '<div class="fill"></div>'; stage.appendChild(s);
			const fill = s.firstChild;
			let v = target < 50 ? 80 : 20;
			const show = () => { fill.style.width = v + "%"; val.textContent = Math.round(v) + " %"; };
			show();
			const ev = recorder(s);
			let active = false;
			const set = (e) => { const r = s.getBoundingClientRect(); v = Math.max(0, Math.min(100, ((e.clientX - r.left) / r.width) * 100)); show(); };
			s.addEventListener("pointerdown", (e) => { active = true; set(e); });
			s.addEventListener("pointermove", (e) => { if (active) set(e); });
			s.addEventListener("pointerup", () => { active = false; });
			const t0 = performance.now();
			const done = button("Hotovo", () => {
				tries.push({ target, value: Math.round(v), ms: Math.round(performance.now() - t0), events: ev.slice() });
				next();
			});
			done.id = "sdone";
		};
		next();
	});
}

function flingTask(count) {
	return new Promise((resolve) => {
		say(`Švihni po seznamu ${count}× nahoru a dolů (svižně, jako na telefonu).`);
		const list = document.createElement("div"); list.id = "list";
		for (let i = 1; i <= 200; i++) { const d = document.createElement("div"); d.textContent = "Položka " + i; list.appendChild(d); }
		stage.appendChild(list);
		const ev = [];
		list.addEventListener("pointerdown", (e) => ev.push(["down", +e.timeStamp.toFixed(2), e.clientX, e.clientY]));
		list.addEventListener("pointerup", (e) => ev.push(["up", +e.timeStamp.toFixed(2), e.clientX, e.clientY]));
		const scrolls = [];
		list.addEventListener("scroll", () => scrolls.push([+performance.now().toFixed(2), list.scrollTop]));
		button("Hotovo", () => resolve({ events: ev, scrolls }), document.getElementById("text"));
	});
}

function rate() {
	return new Promise((resolve) => {
		clear();
		say("Jak se to celé v tomhle kole ovládalo? 1 = špatně, 5 = výborně.");
		const box = document.createElement("div"); box.className = "center"; stage.appendChild(box);
		const row = document.createElement("div"); row.className = "rate"; box.appendChild(row);
		let score = 0;
		for (let i = 1; i <= 5; i++) {
			const b = button(String(i), () => { score = i; [...row.children].forEach((x) => x.classList.toggle("sel", x === b)); go.disabled = false; }, row);
		}
		const go = button("Další", () => resolve(score), box);
		go.disabled = true;
	});
}

async function runRound() {
	label = String.fromCharCode(65 + round);
	roundEl.textContent = `Kolo ${label} (${round + 1}/${rounds})`;
	clear();
	say("Přepínám nastavení…");
	const r = await api("/api/round", { round });
	if (r.status !== "ok") say("Chyba přepnutí: " + r.status);
	await wait(1500);
	result = { round, label, tasks: {}, ua: navigator.userAgent, dpr: devicePixelRatio, w: innerWidth, h: innerHeight };
	const steps = [["still", () => stillTask()], ["small", () => smallMoveTask(4)], ["circles", () => circlesTask(6)], ["slider", () => sliderTask([37, 62])], ["fling", () => flingTask(5)]];
	for (let i = 0; i < steps.length; i++) {
		const [name, run] = steps[i];
		stepEl.textContent = `úkol ${i + 1}/${steps.length}`;
		clear();
		await task(name, "start");
		result.tasks[name] = await run();
		await task(name, "end");
	}
	stepEl.textContent = "";
	result.score = await rate();
	await api("/api/result", result);
}

async function debugTask(name) {
	round = 0;
	roundEl.textContent = "Debug " + name;
	const runs = { still: () => stillTask(), small: () => smallMoveTask(2), circles: () => circlesTask(3), slider: () => sliderTask([37]), fling: () => flingTask(2) };
	const data = await runs[name]();
	await api("/api/debug", { task: name, data, w: innerWidth, h: innerHeight });
	say("debug saved");
}

async function main() {
	const only = new URLSearchParams(location.search).get("task");
	if (only) return debugTask(only);
	const s = await api("/api/start");
	rounds = s.rounds;
	roundEl.textContent = "Touch lab";
	say(`Projdeš ${rounds} kol se stejnými úkoly. Každé kolo má jiné nastavení dotyku (nevíš které). Úkoly: držet prst v klidu, malé posuny tečky, malé kroužky, přesný posuvník, švihy po seznamu. Na konci kola dáš známku.`);
	await new Promise((r) => { const box = document.createElement("div"); box.className = "center"; stage.appendChild(box); button("Start", r, box); });
	for (round = 0; round < rounds; round++) await runRound();
	clear();
	say("Hotovo, díky! Vracím normální nastavení.");
	await api("/api/finish");
	roundEl.textContent = "Touch lab: konec";
}

main().catch((e) => say("Chyba: " + e));

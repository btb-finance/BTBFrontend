/* PSX Lens site script: search palette, theme, sign-in badge, copy, and the small interactive widgets. */
(function () {
  "use strict";
  var $ = function (s, r) { return (r || document).querySelector(s); };
  var $$ = function (s, r) { return Array.prototype.slice.call((r || document).querySelectorAll(s)); };
  var esc = function (s) { return String(s == null ? "" : s).replace(/[&<>"']/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]; }); };
  var fmt2 = function (n) { return n == null ? "" : Number(n).toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 }); };
  var pct = function (n) { return n == null ? "" : (n > 0 ? "+" : "") + Number(n).toFixed(2) + "%"; };
  function call(fn, args) {
    return fetch("/api/me/app/" + fn, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}) })
      .then(function (r) { return r.json().then(function (j) { return { ok: r.ok, status: r.status, j: j }; }, function () { return { ok: r.ok, status: r.status, j: null }; }); })
      .then(function (x) {
        if (!x.ok) throw new Error((x.j && x.j.error && x.j.error.message) || "request failed (" + x.status + ")");
        var d = x.j && x.j.data;
        if (d && Array.isArray(d.__error)) throw new Error(String(d.__error[1] || d.__error[0]));
        return d;
      });
  }

  /* ---- theme ---- */
  var KEY = "psxlens-theme";
  var icons = {
    system: '<circle cx="12" cy="12" r="9"></circle><path d="M12 3a9 9 0 0 1 0 18Z" fill="currentColor"></path>',
    light: '<circle cx="12" cy="12" r="4"></circle><path d="M12 2v2M12 20v2m-7.07-14.07 1.41 1.41m11.32 11.32 1.41 1.41M2 12h2m16 0h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"></path>',
    dark: '<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"></path>'
  };
  function themeNow() { try { var t = localStorage.getItem(KEY); return t === "light" || t === "dark" ? t : "system"; } catch (e) { return "system"; } }
  function paintTheme() { var c = themeNow(); $$("[data-psx-theme-icon]").forEach(function (s) { s.innerHTML = icons[c]; }); $$("[data-psx-theme]").forEach(function (b) { b.setAttribute("aria-label", "Colour theme: " + c); }); }
  document.addEventListener("click", function (e) {
    var b = e.target.closest("[data-psx-theme]");
    if (!b) return;
    var order = ["system", "light", "dark"], n = order[(order.indexOf(themeNow()) + 1) % 3], el = document.documentElement;
    if (n === "system") el.removeAttribute("data-theme"); else el.setAttribute("data-theme", n);
    try { if (n === "system") localStorage.removeItem(KEY); else localStorage.setItem(KEY, n); } catch (x) {}
    paintTheme();
  });
  paintTheme();

  /* ---- copy buttons ---- */
  document.addEventListener("click", function (e) {
    var b = e.target.closest("button");
    if (!b || b.textContent.trim() !== "Copy") return;
    var prev = b.previousElementSibling, text = b.getAttribute("data-copy");
    if (!text && prev) { var vis = prev.querySelector(".sm\\:inline"); text = (vis || prev).textContent.trim(); }
    if (!text) return;
    try { navigator.clipboard.writeText(text).then(function () { b.textContent = "Copied"; setTimeout(function () { b.textContent = "Copy"; }, 1500); }); } catch (x) {}
  });

  /* ---- share (phones get the share sheet) ---- */
  document.addEventListener("click", function (e) {
    var a = e.target.closest("[data-share-url]");
    if (!a || typeof navigator.share !== "function" || !window.matchMedia("(pointer: coarse)").matches) return;
    e.preventDefault();
    navigator.share({ text: a.getAttribute("data-share-text"), url: a.getAttribute("data-share-url") }).catch(function () {});
  });

  /* ---- search palette ---- */
  var index = null, loading = null, RK = "psxlens-recent-symbols";
  var POPULAR = ["OGDC", "FFC", "UBL", "LUCK", "MARI", "EFERT", "MCB", "PSO"];
  var PAGES = [["/screener", "Find stocks", "The screener: filter every listed company"], ["/dividends", "Dividends", "Payouts still open, and the last day to buy"], ["/sectors", "Sectors", "Each sector by move, valuation and size"], ["/compare", "Compare", "Up to eight companies side by side"], ["/portfolio", "Portfolio", "Your holdings"], ["/api-access", "API & AI", "Keys, REST, OpenAPI and MCP"]];
  function recent() { try { var v = JSON.parse(localStorage.getItem(RK) || "[]"); return Array.isArray(v) ? v.slice(0, 5) : []; } catch (e) { return []; } }
  function pushRecent(s) { try { localStorage.setItem(RK, JSON.stringify([s].concat(recent().filter(function (x) { return x !== s; })).slice(0, 5))); } catch (e) {} }
  function loadIndex() {
    if (index) return Promise.resolve(index);
    if (!loading) loading = fetch("/api/symbols").then(function (r) { return r.ok ? r.json() : { data: [] }; }).then(function (j) { var d = j.data || []; if (d.length) index = d; else loading = null; return d; }).catch(function () { loading = null; return []; });
    return loading;
  }
  function rank(rows, q) {
    var Q = q.trim().toUpperCase(); if (!Q) return [];
    var sc = [];
    rows.forEach(function (r) {
      var n = (r.n || "").toUpperCase(), s = -1;
      if (r.s === Q) s = 0; else if (r.s.indexOf(Q) === 0) s = 1; else if (n.indexOf(Q) === 0) s = 2; else if (r.s.indexOf(Q) >= 0) s = 3;
      else if (n.split(/\s+/).some(function (w) { return w.indexOf(Q) === 0; })) s = 4; else if (n.indexOf(Q) >= 0) s = 5;
      if (s >= 0) sc.push([s, r]);
    });
    sc.sort(function (a, b) { return a[0] - b[0] || a[1].s.length - b[1].s.length || a[1].s.localeCompare(b[1].s); });
    return sc.slice(0, 8).map(function (x) { return x[1]; });
  }
  function openPalette(opts) {
    opts = opts || {};
    var prevFocus = document.activeElement, overflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    var wrap = document.createElement("div");
    wrap.setAttribute("role", "dialog"); wrap.setAttribute("aria-modal", "true"); wrap.setAttribute("aria-label", "Search");
    wrap.className = "fixed inset-0 z-50 flex items-start justify-center bg-black/55 px-3 pt-[10vh] backdrop-blur-[6px]";
    wrap.innerHTML = '<div class="flex max-h-[72vh] w-full max-w-[640px] flex-col overflow-hidden rounded-card bg-bg shadow-[0_30px_80px_rgba(0,0,0,0.5)] ring-1 ring-line"><div class="flex items-center gap-3 px-5"><span class="text-muted"><svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/></svg></span><input class="h-[64px] min-w-0 flex-1 bg-transparent text-[17px] text-ink outline-none placeholder:text-muted2" aria-label="Search" role="combobox" spellcheck="false" autocomplete="off" placeholder="' + esc(opts.placeholder || "Search stocks, companies and pages") + '"><button type="button" data-x class="tnum flex min-h-[44px] min-w-[44px] shrink-0 items-center justify-center rounded-control bg-chrome px-2 text-[12px] font-medium text-muted hover:text-ink">esc</button></div><div class="h-px bg-line"></div><div data-list role="listbox" class="min-h-0 flex-1 overflow-y-auto p-2.5"></div><div class="hidden items-center gap-5 border-t border-line px-5 py-3 text-[12.5px] text-muted2 sm:flex"><span>&uarr; &darr; to move</span><span>&crarr; ' + esc(opts.hint || "to open") + '</span><span>esc to close</span><span class="ml-auto">Delayed prices, read after each session</span></div></div>';
    document.body.appendChild(wrap);
    var input = $("input", wrap), list = $("[data-list]", wrap), items = [], active = 0, rows = index;
    function close() { document.body.removeChild(wrap); document.body.style.overflow = overflow; document.removeEventListener("keydown", onDoc, true); if (prevFocus && prevFocus.focus) prevFocus.focus(); }
    function act(it) { close(); if (it.s) { pushRecent(it.s); opts.onPick(it.s); } else window.location.href = it.href; }
    function stockRow(r, i) {
      var c = r.c;
      return '<button type="button" role="option" data-i="' + i + '" class="flex w-full items-center gap-3 rounded-control px-3 py-2.5 text-left transition-colors hover:bg-panel"><span class="flex h-[32px] w-[32px] shrink-0 items-center justify-center rounded-full bg-panel2 text-[13px] font-bold text-ink">' + esc(r.s.charAt(0)) + '</span><span class="min-w-0 flex-1"><span class="block text-[14px] font-semibold text-ink">' + esc(r.s) + '</span><span class="block truncate text-[12.5px] text-muted2">' + esc([r.n, r.sec].filter(Boolean).join(" · ") || " ") + '</span></span><span class="tnum shrink-0 text-right"><span class="block text-[13px] text-ink">' + (r.p == null ? "" : "Rs " + fmt2(r.p)) + '</span><span class="block text-[12.5px] ' + (c == null ? "text-muted2" : c >= 0 ? "text-up" : "text-down") + '">' + pct(c) + '</span></span></button>';
    }
    function head(t) { return '<div class="px-3 pb-1.5 pt-3 text-[12.5px] font-medium text-muted2">' + t + '</div>'; }
    function render() {
      var q = input.value, skip = opts.exclude || [], all = (rows || []).filter(function (r) { return skip.indexOf(r.s) < 0; }), html = "";
      items = [];
      if (q.trim()) {
        var m = rank(all, q);
        if (m.length) { html += head("Stocks"); m.forEach(function (r, i) { items.push({ s: r.s }); html += stockRow(r, i); }); }
        else html += '<p class="px-3 py-6 text-[13px] text-muted2">' + (rows == null ? "Loading the symbol list…" : (rows.length === 0 ? "The symbol list is unavailable right now. Press Enter to use it as a ticker." : "No match for “" + esc(q.trim()) + "”. Try a ticker like OGDC, or part of a company name such as Lucky or Engro.")) + '</p>';
      } else {
        var rec = recent(), st = rec.concat(POPULAR.filter(function (s) { return rec.indexOf(s) < 0; })).slice(0, 8).filter(function (s) { return skip.indexOf(s) < 0; });
        var by = {}; (rows || []).forEach(function (r) { by[r.s] = r; });
        html += head(rec.length ? "Recent and popular" : "Popular");
        st.forEach(function (s, i) { items.push({ s: s }); html += stockRow(by[s] || { s: s, n: null, sec: null, p: null, c: null }, i); });
        if (opts.pages !== false) {
          html += head("Pages");
          PAGES.forEach(function (p) { var i = items.length; items.push({ href: p[0] }); html += '<button type="button" role="option" data-i="' + i + '" class="flex w-full items-center gap-3 rounded-control px-3 py-2.5 text-left transition-colors hover:bg-panel"><span class="flex h-[32px] w-[32px] shrink-0 items-center justify-center rounded-control bg-chrome text-ink">&rarr;</span><span class="min-w-0 flex-1"><span class="block text-[14px] font-semibold text-ink">' + esc(p[1]) + '</span><span class="block truncate text-[12.5px] text-muted2">' + esc(p[2]) + '</span></span></button>'; });
        }
      }
      list.innerHTML = html; mark();
    }
    function mark() { $$("[data-i]", list).forEach(function (b) { b.classList.toggle("bg-panel2", +b.getAttribute("data-i") === active); }); var a = $('[data-i="' + active + '"]', list); if (a && a.scrollIntoView) a.scrollIntoView({ block: "nearest" }); }
    function onDoc(e) { if (e.key === "Escape") { e.preventDefault(); close(); } }
    document.addEventListener("keydown", onDoc, true);
    input.addEventListener("input", function () { active = 0; render(); });
    input.addEventListener("keydown", function (e) {
      if (e.key === "ArrowDown") { e.preventDefault(); active = Math.min(active + 1, Math.max(items.length - 1, 0)); mark(); }
      else if (e.key === "ArrowUp") { e.preventDefault(); active = Math.max(active - 1, 0); mark(); }
      else if (e.key === "Enter") { e.preventDefault(); if (items[active]) act(items[active]); else if (input.value.trim()) act({ s: input.value.trim().toUpperCase() }); }
    });
    list.addEventListener("click", function (e) { var b = e.target.closest("[data-i]"); if (b) act(items[+b.getAttribute("data-i")]); });
    list.addEventListener("mousemove", function (e) { var b = e.target.closest("[data-i]"); if (b) { active = +b.getAttribute("data-i"); mark(); } });
    wrap.addEventListener("mousedown", function (e) { if (e.target === wrap) close(); });
    $("[data-x]", wrap).addEventListener("click", close);
    render(); input.focus();
    loadIndex().then(function (d) { rows = d; render(); });
  }
  document.addEventListener("click", function (e) {
    var b = e.target.closest("[data-psx-search]");
    if (!b) return;
    if (b.getAttribute("data-psx-search") === "compare") {
      var sel = (b.getAttribute("data-compare-selected") || "").split(",").filter(Boolean);
      openPalette({ pages: false, exclude: sel, hint: "to add", placeholder: "Add another company", onPick: function (s) { sel.push(s); window.location.href = "/compare?symbols=" + sel.slice(0, 8).join(","); } });
    } else openPalette({ onPick: function (s) { window.location.href = "/stocks/" + encodeURIComponent(s); } });
  });
  document.addEventListener("keydown", function (e) {
    var isK = e.key.toLowerCase() === "k" && (e.metaKey || e.ctrlKey);
    if (!isK && (e.key !== "/" || e.metaKey || e.ctrlKey || e.altKey)) return;
    var t = e.target, tag = t && t.tagName;
    if (!isK && (tag === "INPUT" || tag === "TEXTAREA" || (t && t.isContentEditable))) return;
    if ($('[role="dialog"][aria-label="Search"]')) return;
    e.preventDefault(); openPalette({ onPick: function (s) { window.location.href = "/stocks/" + encodeURIComponent(s); } });
  });

  /* ---- sign-in badge ---- */
  var viewer = null;
  function authBox() { return $("[data-psx-auth]"); }
  function paintAuth() {
    var box = authBox(); if (!box || !viewer) return;
    var btn = $("button", box), av = $("[data-psx-avatar]", box), lab = $("[data-psx-authlabel]", box);
    if (viewer.authenticated && viewer.email) {
      av.textContent = viewer.email.charAt(0).toUpperCase(); if (lab) lab.remove();
      btn.setAttribute("aria-label", "Account"); btn.title = viewer.email;
      btn.insertAdjacentHTML("beforeend", '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg>');
      btn.dataset.signedIn = "1";
    }
  }
  function signedIn() { return viewer && viewer.authenticated; }
  document.addEventListener("click", function (e) {
    var box = e.target.closest("[data-psx-auth]");
    var menu = $("[data-psx-menu]");
    if (!box) { if (menu) menu.remove(); return; }
    if (!signedIn()) { window.location.href = "/api/auth/google?next=" + encodeURIComponent(location.pathname + location.search); return; }
    if (menu) { menu.remove(); return; }
    box.insertAdjacentHTML("beforeend", '<div data-psx-menu class="absolute right-0 top-[44px] z-40 flex w-[240px] flex-col gap-1 rounded-control bg-panel p-2 shadow-2xl ring-1 ring-line"><span class="truncate px-3 py-2 text-[12.5px] text-muted">' + esc(viewer.email) + '</span><a href="/portfolio" class="flex min-h-[44px] items-center rounded-control px-3 text-[13px] text-ink hover:bg-panel2">Portfolio</a><a href="/api-access" class="flex min-h-[44px] items-center rounded-control px-3 text-[13px] text-ink hover:bg-panel2">API keys</a><button type="button" data-psx-signout class="min-h-[44px] rounded-control px-3 text-left text-[13px] text-ink hover:bg-panel2">Sign out</button></div>');
  });
  document.addEventListener("click", function (e) {
    if (!e.target.closest("[data-psx-signout]")) return;
    fetch("/api/auth/logout", { method: "POST" }).finally(function () { location.reload(); });
  });
  var viewerP = call("viewer", {}).then(function (v) { viewer = v && v.authenticated ? { authenticated: true, email: v.email || null, user_type: v.user_type } : { authenticated: false }; paintAuth(); return viewer; }).catch(function () { viewer = { authenticated: false }; return viewer; });

  /* ---- watch button ---- */
  document.addEventListener("click", function (e) {
    var b = e.target.closest("[data-watch]"); if (!b) return;
    viewerP.then(function (v) {
      if (!v.authenticated) { window.location.href = "/api/auth/google?next=" + encodeURIComponent(location.pathname); return; }
      var on = b.dataset.on !== "1";
      call("setWatched", { symbol: b.getAttribute("data-watch"), watched: on }).then(function () { b.dataset.on = on ? "1" : "0"; b.innerHTML = on ? "&#9733; Watching" : "&#9734; Watch"; }).catch(function (x) { alert(x.message); });
    });
  });
  viewerP.then(function (v) {
    var w = $("[data-watch]"); if (!w || !v.authenticated) return;
    call("listWatchlist", {}).then(function (l) { var arr = (l && (l.symbols || l.watchlist || l)) || []; var sy = w.getAttribute("data-watch"); if (Array.isArray(arr) && arr.some(function (x) { return (x.symbol || x) === sy; })) { w.dataset.on = "1"; w.innerHTML = "&#9733; Watching"; } }).catch(function () {});
  });

  /* ---- home: your stocks today ---- */
  var ms = $("[data-psx-mystocks]");
  if (ms) {
    var signedOutCard = '<section class="flex flex-col gap-2 rounded-card border border-dashed border-line bg-panel p-4 sm:flex-row sm:items-center sm:p-5"><div class="min-w-0 flex-1"><p class="text-[14px] font-semibold text-ink">Your stocks, every day</p><p class="text-[13px] text-muted">Watch a stock (☆ on its page) and see here when it moves, goes ex-dividend, or files something new.</p></div><a href="/api/auth/google?next=%2F" class="inline-flex h-[34px] shrink-0 items-center justify-center self-start rounded-[10px] bg-ink px-3 text-[12.5px] font-bold text-bg sm:self-auto">Sign in with Google</a></section>';
    ms.innerHTML = signedOutCard;
    viewerP.then(function (v) {
      if (!v.authenticated) return;
      call("digest", {}).then(function (d) {
        if (!d) return;
        var h = '<section class="flex flex-col gap-3 rounded-card bg-panel p-4 sm:p-5"><div class="flex flex-wrap items-baseline justify-between gap-2"><h2 class="text-[16px] font-bold text-ink">Your stocks today</h2><span class="text-[13px] text-muted">' + esc(d.headline) + '</span></div>';
        if ((d.items || []).length) {
          h += '<ul class="flex flex-col">';
          d.items.slice(0, 8).forEach(function (it) {
            h += '<li class="border-t border-linesoft first:border-0"><a href="/stocks/' + esc(it.symbol) + '" class="flex items-start gap-3 py-2.5 hover:bg-panel2/50"><span class="min-w-0 flex-1"><span class="flex items-center gap-2"><strong class="text-[14px] text-ink">' + esc(it.symbol) + '</strong><span class="text-[12px] text-muted2">' + (it.held ? "you hold" : "watching") + '</span></span>' + ((it.events || []).length ? it.events.slice(0, 2).map(function (ev) { return '<span class="block text-[12.5px] leading-snug text-ink3">' + esc(ev.text) + '</span>'; }).join("") : '<span class="block text-[12.5px] text-muted2">No news</span>') + '</span><span class="tnum shrink-0 text-right"><span class="block text-[13px] font-semibold text-ink">' + (it.price != null ? "Rs " + fmt2(it.price) : "") + '</span>' + (it.change_pct != null ? '<span class="block text-[12.5px] font-semibold ' + (it.change_pct >= 0 ? "text-up" : "text-down") + '">' + pct(it.change_pct) + '</span>' : "") + '</span></a></li>';
          });
          h += "</ul>";
        }
        ms.innerHTML = h + '<p class="text-[12px] text-muted2">' + esc(d.note) + "</p></section>";
      }).catch(function () {});
    });
  }

  /* ---- P/E coins (screener) ---- */
  var pe = $("[data-pe-coins]");
  if (pe) {
    var rowsPe = JSON.parse(pe.getAttribute("data-pe-coins") || "[]");
    var pick = function (i) {
      var r = rowsPe[i], yrs = Math.max(1, Math.round(r.pe));
      $("[data-pe-text]", pe).innerHTML = esc(r.name) + ": you pay <span class=\"tnum text-[#aeb9ff]\">Rs " + r.pe.toFixed(2) + "</span> for every <span class=\"text-[#7fe0b8]\">Rs 1</span> of yearly profit.";
      var c = ""; for (var k = 0; k < yrs; k++) c += '<span class="pop h-[24px] w-[24px] rounded-full border-2 border-[#c9901f] bg-[#f4b740]" style="animation-delay:' + (k * 0.05) + 's"></span>';
      $("[data-pe-coins-row]", pe).innerHTML = c;
      $("[data-pe-years]", pe).innerHTML = "Each coin is a year: if profit stayed exactly the same, about <strong class=\"tnum text-white\">" + yrs + " years</strong> of it would add up to today's share price.";
      $$("[data-pe-i]", pe).forEach(function (b) { var on = +b.getAttribute("data-pe-i") === i; b.setAttribute("aria-pressed", on); b.className = "h-[34px] rounded-[10px] px-3 text-[12.5px] font-semibold transition-colors " + (on ? "bg-accent text-white" : "bg-[#141d30] text-[#c5cce0] hover:text-white"); });
    };
    pe.addEventListener("click", function (e) { var b = e.target.closest("[data-pe-i]"); if (b) pick(+b.getAttribute("data-pe-i")); });
    if (rowsPe.length) pick(0);
  }

  /* ---- dividends: steps and calculator ---- */
  var ds = $("[data-div-steps]");
  if (ds) {
    var panel = $("[data-step-panel]", ds), steps = JSON.parse(panel.getAttribute("data-steps") || "[]");
    ds.addEventListener("click", function (e) {
      var b = e.target.closest("[data-step]"); if (!b) return;
      var i = +b.getAttribute("data-step");
      $$("[data-step]", ds).forEach(function (x) { var on = x === b; x.setAttribute("aria-pressed", on); x.className = "flex w-full flex-col items-start gap-1 rounded-card border-2 p-3.5 text-left transition-colors " + (on ? (i === 2 ? "border-down bg-down text-white" : "border-accent bg-accent text-white") : "border-line bg-panel text-ink3 hover:border-accent/40"); });
      panel.className = "rounded-card p-5 " + (i === 2 ? "bg-down/10" : i === 1 ? "bg-up/10" : "bg-accent/10");
      panel.innerHTML = '<p class="text-[14px] font-extrabold text-ink">' + esc(steps[i][0]) + '</p><p class="mt-1 text-[14px] leading-relaxed text-ink3">' + esc(steps[i][1]) + "</p>";
    });
  }
  var dc = $("[data-div-calc]");
  if (dc) {
    var amt = $("#calc-amt", dc), cur = dc.getAttribute("data-first") || "", out = $("[data-calc-out]", dc), seq = 0, timer;
    var rs = function (v) { return "Rs " + Math.round(v).toLocaleString("en-US"); };
    var esc2 = function (t) { return String(t == null ? "" : t).replace(/[&<>"]/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]; }); };
    var num = function () { return parseInt((amt.value || "").replace(/[^0-9]/g, ""), 10) || 0; };
    var setSym = function (s) { cur = s; $("[data-calc-cur]", dc).textContent = s; };
    var stat = function (k, v, sub) { return '<div class="lx-calc-s"><span class="lx-label">' + k + '</span><b class="lx-num">' + v + "</b>" + (sub ? '<small class="lx-label">' + sub + "</small>" : "") + "</div>"; };
    var show = function (d) {
      if (!d || d.price == null) { out.innerHTML = '<p class="lx-label">' + esc2((d && (d.message || (d.error && d.error.message))) || "No price for that company yet. Try another symbol.") + "</p>"; return; }
      var f = d.after_tax.filer, nf = d.after_tax.non_filer;
      var head = d.shares > 0
        ? '<p class="lx-calc-big"><b class="lx-num">' + rs(d.yearly_before_tax) + '</b> a year</p><p class="lx-calc-say">' + esc2(rs(d.amount || d.cost)) + " buys " + d.shares.toLocaleString("en-US") + " shares of " + esc2(d.name || d.symbol) + " at " + esc2("Rs " + d.price) + ". If it pays what it paid in the last 12 months (Rs " + d.dps_last_12m + " a share), that is about " + rs(d.yearly_before_tax) + " a year before tax.</p>"
        : '<p class="lx-calc-say">That is not enough for one share of ' + esc2(d.name || d.symbol) + " at " + esc2("Rs " + d.price) + ".</p>";
      out.innerHTML = head + '<div class="lx-calc-grid">' +
        stat("A month, on average", rs(d.monthly_average_before_tax), "before tax") +
        stat("After tax, filer", rs(f.yearly), f.tax_rate_pct + "% withheld") +
        stat("After tax, non-filer", rs(nf.yearly), nf.tax_rate_pct + "% withheld") +
        stat("Yield", Number(d.yield_pct).toFixed(1) + "%", "before tax") +
        (d.yearly_at_5y_average != null ? stat("At its 5-year average", rs(d.yearly_at_5y_average), "Rs " + Number(d.dps_5y_average).toFixed(2) + " a share") : "") +
        stat("Shares cost", rs(d.cost), d.left_over ? rs(d.left_over) + " left over" : "") +
        '</div><p class="lx-calc-note">' + esc2(d.note) + ' <a href="/stocks/' + encodeURIComponent(d.symbol) + '/dividends">See its payout record</a></p>';
    };
    var run = function () {
      var s = cur, a = num();
      $$("[data-calc-sym]", dc).forEach(function (b) { b.setAttribute("aria-pressed", b.getAttribute("data-calc-sym") === s); });
      $$("[data-calc-amt]", dc).forEach(function (b) { b.setAttribute("aria-pressed", +b.getAttribute("data-calc-amt") === a); });
      if (!s || !a) { out.innerHTML = '<p class="lx-label">Type an amount and pick a company.</p>'; return; }
      var my = ++seq;
      fetch("/api/calc/dividend-income?symbol=" + encodeURIComponent(s) + "&amount=" + a).then(function (r) { return r.json(); }).then(function (j) { if (my === seq) show(j.data || j); }).catch(function () { if (my === seq) out.innerHTML = '<p class="lx-label">Could not work it out right now. Try again.</p>'; });
    };
    var later = function () { clearTimeout(timer); timer = setTimeout(run, 250); };
    amt.addEventListener("input", function () { var n = num(); amt.value = n ? n.toLocaleString("en-US") : ""; later(); });
    dc.addEventListener("click", function (e) {
      var b = e.target.closest("button"); if (!b) return;
      if (b.hasAttribute("data-calc-find")) { loadIndex(); openPalette({ pages: false, placeholder: "Search any company for the calculator", onPick: function (s) { setSym(s); run(); } }); return; }
      if (b.hasAttribute("data-calc-sym")) setSym(b.getAttribute("data-calc-sym"));
      if (b.hasAttribute("data-calc-amt")) amt.value = (+b.getAttribute("data-calc-amt")).toLocaleString("en-US");
      run();
    });
    run();
  }

  /* ---- compare: head-to-head tabs ---- */
  var du = $("[data-duel]");
  if (du) du.addEventListener("click", function (e) {
    var b = e.target.closest("[data-duel-tab]"); if (!b) return;
    var t = b.getAttribute("data-duel-tab");
    $$("[data-duel-tab]", du).forEach(function (x) { var on = x === b; x.setAttribute("aria-pressed", on); x.className = "inline-flex h-[32px] items-center gap-1.5 whitespace-nowrap rounded-[9px] px-2.5 text-[12.5px] font-semibold transition-colors " + (on ? "bg-bg text-ink shadow-sm" : "text-muted hover:text-ink"); });
    $$("[data-group]", du).forEach(function (r) { r.style.display = t === "all" || r.getAttribute("data-group") === t ? "" : "none"; });
  });

  /* ---- portfolio ---- */
  var pf = $("#psx-portfolio");
  if (pf) {
    var rsF = function (v) { return v == null ? "" : "Rs " + fmt2(v); };
    var sgn = function (v) { if (v == null) return ""; if (Math.abs(v) < 0.005) return "Rs " + fmt2(0); return (v > 0 ? "+" : "−") + "Rs " + fmt2(Math.abs(v)); };
    var tn = function (v) { return v == null || v === 0 ? "text-ink3" : v > 0 ? "text-up" : "text-down"; };
    var pid = null; try { pid = localStorage.getItem("psxlens:portfolio"); } catch (e) {}
    var state = { portfolios: [], summary: null, txns: [], flash: "", err: "", bench: null, analysis: null };
    var qs = new URLSearchParams(location.search), addSym = (qs.get("add") || "").toUpperCase();
    var signinErr = qs.get("signin");
    var card = function (title, inner) { return '<section class="flex min-w-0 flex-col gap-5 rounded-hero bg-panel p-5 sm:p-7">' + (title ? '<h2 class="text-[14px] font-semibold tracking-[-0.02em] text-ink">' + esc(title) + "</h2>" : "") + inner + "</section>"; };
    var showSignedOut = function () {
      pf.innerHTML = ""; pf.appendChild(document.getElementById("psx-pf-signedout").content.cloneNode(true));
      if (signinErr) { var er = $("#pf-error", pf); er.hidden = false; er.textContent = signinErr === "cancelled" ? "Sign-in cancelled." : "Sign-in did not finish (" + signinErr + "). Please try again."; }
    };
    var render = function () {
      var s = state.summary; if (!s) return;
      var h = '<div class="flex flex-col gap-4">';
      if (state.flash) h += '<p class="rounded-control bg-up/10 px-4 py-2.5 text-[13px] text-up">' + esc(state.flash) + "</p>";
      if (state.err) h += '<p role="alert" class="rounded-control bg-down/10 px-4 py-2.5 text-[13px] text-down">' + esc(state.err) + "</p>";
      h += '<div class="flex flex-wrap items-center gap-2"><label class="sr-only" for="pf-sel">Portfolio</label><select id="pf-sel" class="h-[34px] rounded-[10px] bg-panel2 px-2 text-[13px] text-ink">' + state.portfolios.map(function (p) { return '<option value="' + esc(p.id) + '"' + (p.id === s.portfolio_id ? " selected" : "") + ">" + esc(p.name) + "</option>"; }).join("") + '</select><button type="button" data-pf="new" class="inline-flex h-[34px] items-center rounded-[10px] bg-panel2 px-3 text-[12.5px] font-semibold text-ink3 hover:text-ink">New</button><button type="button" data-pf="rename" class="inline-flex h-[34px] items-center rounded-[10px] bg-panel2 px-3 text-[12.5px] font-semibold text-ink3 hover:text-ink">Rename</button><button type="button" data-pf="delete" class="inline-flex h-[34px] items-center rounded-[10px] bg-panel2 px-3 text-[12.5px] font-semibold text-ink3 hover:text-down">Delete</button><span class="ml-auto"></span><button type="button" data-pf="record" class="inline-flex h-[34px] items-center rounded-[10px] bg-ink px-3 text-[12.5px] font-bold text-bg hover:opacity-90">Record a trade</button></div>';
      if (s.explain && s.explain.headline) h += '<div class="rounded-hero bg-panel p-5 sm:p-7"><h2 class="text-[19px] font-semibold tracking-[-0.03em] text-ink sm:text-[20px]">' + esc(s.explain.headline) + '</h2><p class="mt-2 text-[14px] leading-relaxed text-ink3">' + esc(s.explain.sentence) + "</p></div>";
      var tile = function (l, v, cls) { return '<div class="flex min-w-0 flex-col gap-1.5 rounded-card bg-panel p-3.5 sm:rounded-hero sm:p-5"><div class="text-[12.5px] text-ink2">' + l + '</div><div class="tnum truncate text-[16px] font-semibold tracking-[-0.03em] sm:text-[19px] ' + (cls || "text-ink") + '">' + v + "</div></div>"; };
      h += '<div class="grid grid-cols-2 gap-2 sm:gap-3 lg:grid-cols-5">' + tile("Market value", rsF(s.market_value)) + tile("Cost", rsF(s.cost_basis)) + tile("Total gain or loss", sgn(s.total_pnl), tn(s.total_pnl)) + tile("Today", s.day_pnl == null ? "" : sgn(s.day_pnl), tn(s.day_pnl)) + tile("Dividends received", rsF(s.dividend_income)) + "</div>";
      var open = (s.holdings || []).filter(function (x) { return x.quantity > 0; });
      h += '<div id="pf-bench"></div>';
      h += card("Holdings", open.length ? '<div class="-mx-5 overflow-x-auto sm:-mx-7"><table class="tnum w-full min-w-[760px] text-[13px]"><thead><tr class="border-y border-line text-left text-[12px] text-muted2"><th class="px-5 py-2 font-medium sm:px-7">Company</th><th class="py-2 text-right font-medium">Shares</th><th class="py-2 text-right font-medium">Avg cost</th><th class="py-2 text-right font-medium">Price</th><th class="py-2 text-right font-medium">Value</th><th class="py-2 text-right font-medium">Gain or loss</th><th class="px-5 py-2 text-right font-medium sm:px-7">Today</th></tr></thead><tbody>' + open.map(function (x) { return '<tr class="border-b border-linesoft"><td class="px-5 py-2.5 sm:px-7"><a href="/stocks/' + esc(x.symbol) + '" class="font-semibold text-ink hover:underline">' + esc(x.symbol) + '</a><div class="max-w-[200px] truncate text-[12px] text-muted2">' + esc(x.name || "") + '</div></td><td class="py-2.5 text-right text-ink">' + Number(x.quantity).toLocaleString("en-US") + '</td><td class="py-2.5 text-right text-ink3">' + fmt2(x.average_cost) + '</td><td class="py-2.5 text-right text-ink">' + fmt2(x.price) + '</td><td class="py-2.5 text-right text-ink">' + fmt2(x.market_value) + '</td><td class="py-2.5 text-right ' + tn(x.total_pnl) + '">' + sgn(x.total_pnl) + (x.total_pnl_pct != null ? " (" + pct(x.total_pnl_pct) + ")" : "") + '</td><td class="px-5 py-2.5 text-right sm:px-7 ' + tn(x.day_change_pct) + '">' + pct(x.day_change_pct) + "</td></tr>"; }).join("") + "</tbody></table></div>" : '<p class="text-[14px] text-muted">No holdings yet. Record your first buy.</p>');
      if ((s.allocation || []).length) h += card("Allocation", '<ul class="flex flex-col gap-2">' + s.allocation.map(function (a) { return '<li class="grid grid-cols-[80px_minmax(0,1fr)_auto] items-center gap-3 text-[12.5px]"><span class="font-semibold text-ink">' + esc(a.name) + '</span><span class="h-[8px] rounded-full bg-panel2"><span class="block h-full rounded-full bg-accent" style="width:' + Math.max(2, a.weight) + '%"></span></span><span class="tnum text-ink3">' + Number(a.weight).toFixed(1) + "%</span></li>"; }).join("") + "</ul>");
      h += '<div id="pf-analysis"></div>';
      h += card("Transactions", state.txns.length ? '<div class="-mx-5 overflow-x-auto sm:-mx-7"><table class="tnum w-full min-w-[560px] text-[13px]"><thead><tr class="border-y border-line text-left text-[12px] text-muted2"><th class="px-5 py-2 font-medium sm:px-7">Date</th><th class="py-2 font-medium">Type</th><th class="py-2 font-medium">Symbol</th><th class="py-2 text-right font-medium">Qty</th><th class="py-2 text-right font-medium">Price</th><th class="px-5 py-2 text-right font-medium sm:px-7"></th></tr></thead><tbody>' + state.txns.map(function (t) { return '<tr class="border-b border-linesoft"><td class="px-5 py-2 text-ink3 sm:px-7">' + esc(String(t.timestamp).slice(0, 10)) + '</td><td class="py-2 uppercase text-ink">' + esc(t.txn_type) + '</td><td class="py-2 font-semibold text-ink">' + esc(t.symbol) + '</td><td class="py-2 text-right text-ink">' + Number(t.quantity).toLocaleString("en-US") + '</td><td class="py-2 text-right text-ink">' + fmt2(t.price) + '</td><td class="px-5 py-2 text-right sm:px-7"><button type="button" data-del="' + esc(t.id) + '" class="text-[12px] text-muted2 hover:text-down">Delete</button></td></tr>'; }).join("") + "</tbody></table></div>" : '<p class="text-[14px] text-muted">Nothing recorded yet.</p>');
      h += '<div id="pf-form"></div></div>';
      pf.innerHTML = h;
      paintBench(); paintAnalysis();
      if (addSym) { openForm("buy", addSym); addSym = ""; }
    };
    // Best effort: a comparison or forecast that cannot be computed is simply not shown. They fill their own slots so
    // that a late answer never rebuilds the page (and an open trade form) under the reader.
    var paintBench = function () {
      var el = $("#pf-bench", pf), b = state.bench; if (!el) return;
      if (!b || !b.comparable) { el.innerHTML = ""; return; }
      var ahead = b.portfolio_pct != null && b.benchmark_pct != null ? b.portfolio_pct >= b.benchmark_pct : null;
      el.innerHTML = '<div class="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-hero bg-panel px-5 py-4"><span class="text-[13px] text-ink2">Against KSE-100 constituents</span><span class="tnum text-[13px]"><span class="text-muted">You </span><span class="font-semibold ' + tn(b.portfolio_pct) + '">' + pct(b.portfolio_pct) + '</span><span class="text-muted"> vs </span><span class="font-semibold ' + tn(b.benchmark_pct) + '">' + pct(b.benchmark_pct) + "</span></span>" +
        (ahead == null ? "" : '<span class="tnum inline-flex shrink-0 items-center whitespace-nowrap rounded-full px-2 py-[4px] text-[11px] font-medium uppercase leading-none tracking-[0.06em]" style="color:var(--color-' + (ahead ? "up" : "down") + ');background:color-mix(in srgb, var(--color-' + (ahead ? "up" : "down") + ') 14%, transparent)">' + (ahead ? "ahead" : "behind") + " by " + Math.abs(b.portfolio_pct - b.benchmark_pct).toFixed(2) + " pts</span>") +
        '<span class="tnum ml-auto text-[12px] text-muted3">since ' + esc(b.from) + "</span>" + (b.note ? '<p class="w-full text-[12px] leading-snug text-muted3">' + esc(b.note) + "</p>" : "") + "</div>";
    };
    var paintAnalysis = function () {
      var el = $("#pf-analysis", pf), a = state.analysis, e = a && a.expected_income_12m; if (!el) return;
      if (!e) { el.innerHTML = ""; return; }
      var rs0 = function (v) { return v == null ? "" : "Rs " + Math.round(v).toLocaleString("en-US"); };
      var rows = [["Dividends, before tax", rs0(e.gross_rs)], ["After tax (filer)", rs0(e.after_tax_filer_rs)], ["After tax (non-filer)", rs0(e.after_tax_non_filer_rs)]];
      var warns = (a.diversification && a.diversification.warnings) || [];
      el.innerHTML = card("The next 12 months", '<p class="-mt-3 text-[13px] leading-snug text-muted">If each company pays what it paid over the last year.</p><dl class="flex flex-col gap-3">' + rows.map(function (r) { return '<div class="flex items-baseline justify-between gap-3"><dt class="text-[13px] text-muted">' + r[0] + '</dt><dd class="tnum text-[14px] font-medium text-ink">' + r[1] + "</dd></div>"; }).join("") + "</dl>" +
        (warns.length ? '<ul class="flex flex-col gap-1.5 rounded-control bg-warn/10 p-3 text-[12.5px] text-warn">' + warns.map(function (w) { return "<li>" + esc(w) + "</li>"; }).join("") + "</ul>" : "") + (e.note ? '<p class="text-[12px] text-muted2">' + esc(e.note) + "</p>" : ""));
    };
    var load = function () {
      return call("listPortfolios", {}).then(function (list) {
        state.portfolios = list.portfolios || [];
        var target = state.portfolios.some(function (p) { return p.id === pid; }) ? pid : (state.portfolios[0] && state.portfolios[0].id);
        pid = target || null; try { if (pid) localStorage.setItem("psxlens:portfolio", pid); } catch (e) {}
        return call("portfolioView", { portfolioId: target });
      }).then(function (res) {
        state.summary = res.summary; state.txns = (res.transactions || []).slice().sort(function (a, b) { return String(b.timestamp).localeCompare(String(a.timestamp)); });
        state.bench = null; state.analysis = null; render();
        var target = pid, still = function () { return pid === target; };
        call("analyze", { portfolioId: target }).then(function (a) { if (still()) { state.analysis = a && a.data && !a.expected_income_12m ? a.data : a; paintAnalysis(); } }).catch(function () {});
        call("benchmark", { portfolioId: target }).then(function (b) { if (still()) { state.bench = b && b.comparable ? b : null; paintBench(); } }).catch(function () {});
      });
    };
    var act = function (fn, done) { state.err = ""; state.flash = ""; return fn().then(function () { state.flash = done; return load(); }).catch(function (e) { state.err = e.message; render(); }); };
    var openForm = function (mode, sym) {
      var f = $("#pf-form", pf); if (!f) return;
      var today = new Date().toISOString().slice(0, 10), inp = "h-[38px] rounded-[10px] bg-panel2 px-3 text-[13px] text-ink";
      f.innerHTML = '<form class="flex flex-col gap-3 rounded-hero bg-panel p-5 sm:p-7"><h2 class="text-[16px] font-semibold text-ink">Record a trade</h2><div class="flex flex-wrap gap-1.5">' + ["buy", "sell", "dividend", "bonus", "split"].map(function (m) { return '<label class="cursor-pointer"><input type="radio" name="type" value="' + m + '" class="peer sr-only"' + (m === mode ? " checked" : "") + '><span class="inline-flex h-[34px] items-center rounded-[10px] bg-panel2 px-3 text-[12.5px] font-semibold capitalize text-ink3 peer-checked:bg-ink peer-checked:text-bg">' + m + "</span></label>"; }).join("") + '</div><div class="grid grid-cols-2 gap-2 sm:grid-cols-5"><input name="symbol" placeholder="Ticker" value="' + esc(sym || "") + '" required class="' + inp + ' uppercase"><input name="quantity" placeholder="Quantity" inputmode="decimal" required class="' + inp + '"><input name="price" placeholder="Price" inputmode="decimal" class="' + inp + '"><input name="fees" placeholder="Fees" inputmode="decimal" class="' + inp + '"><input name="date" type="date" value="' + today + '" required class="' + inp + '"></div><div class="flex gap-2"><button class="inline-flex h-[34px] items-center rounded-[10px] bg-ink px-4 text-[12.5px] font-bold text-bg">Save</button><button type="button" data-pf="cancel" class="inline-flex h-[34px] items-center rounded-[10px] bg-panel2 px-3 text-[12.5px] font-semibold text-ink3">Cancel</button></div></form>';
      f.scrollIntoView({ block: "center" });
      $("form", f).addEventListener("submit", function (ev) {
        ev.preventDefault(); var d = new FormData(ev.target);
        var t = { symbol: String(d.get("symbol")).trim().toUpperCase(), type: d.get("type"), quantity: parseFloat(d.get("quantity")) || 0, price: parseFloat(d.get("price")) || 0, fees: parseFloat(d.get("fees")) || 0, date: d.get("date"), portfolioId: pid || undefined };
        act(function () { return call("recordTransaction", t); }, "Recorded " + String(t.type).toUpperCase() + " " + t.quantity + " " + t.symbol);
      });
    };
    pf.addEventListener("click", function (e) {
      var b = e.target.closest("[data-pf],[data-del]"); if (!b) return;
      var a = b.getAttribute("data-pf");
      if (b.hasAttribute("data-del")) { if (confirm("Delete this transaction?")) act(function () { return call("deleteTransaction", { id: b.getAttribute("data-del"), transactionId: b.getAttribute("data-del"), portfolioId: pid }); }, "Transaction deleted"); }
      else if (a === "record") openForm("buy", "");
      else if (a === "cancel") $("#pf-form", pf).innerHTML = "";
      else if (a === "new") { var n = prompt("Name for the new portfolio"); if (n) act(function () { return call("createPortfolio", { name: n }).then(function (p) { if (p && p.id) pid = p.id; }); }, "Portfolio created"); }
      else if (a === "rename") { var cur = state.portfolios.filter(function (p) { return p.id === pid; })[0], nn = prompt("New name", cur ? cur.name : ""); if (nn) act(function () { return call("renamePortfolio", { portfolioId: pid, name: nn }); }, "Renamed"); }
      else if (a === "delete") { if (confirm("Delete this portfolio and all its trades? This cannot be undone.")) act(function () { return call("deletePortfolio", { portfolioId: pid }).then(function () { pid = null; }); }, "Portfolio deleted"); }
    });
    pf.addEventListener("change", function (e) { if (e.target.id === "pf-sel") { pid = e.target.value; try { localStorage.setItem("psxlens:portfolio", pid); } catch (x) {} load(); } });
    viewerP.then(function (v) {
      if (!v.authenticated) return showSignedOut();
      load().catch(function (e) { pf.innerHTML = card("Your ledger could not be loaded", '<p class="text-[14px] text-muted">' + esc(e.message) + ' Reload in a moment.</p>'); });
    });
  }
})();

/* PSX Lens account widgets: API keys, connected apps, the developer's own apps. Ported from api-keys.tsx and dev-apps.tsx. */
(function () {
  "use strict";
  var $ = function (s, r) { return (r || document).querySelector(s); };
  var esc = function (s) { return String(s == null ? "" : s).replace(/[&<>"']/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]; }); };
  function call(fn, args) {
    return fetch("/api/me/app/" + fn, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}) })
      .then(function (r) { return r.json().then(function (j) { return { ok: r.ok, status: r.status, j: j }; }, function () { return { ok: r.ok, status: r.status, j: null }; }); })
      .then(function (x) {
        if (!x.ok) throw new Error((x.j && x.j.error && x.j.error.message) || "request failed (" + x.status + ")");
        var d = x.j && x.j.data;
        if (d && Array.isArray(d.__error)) throw new Error(String(d.__error[1] || d.__error[0]));
        return d;
      });
  }
  var mounts = ["[data-psx-keys]", "[data-psx-connected]", "[data-psx-myapps]", "[data-psx-signin]"].map(function (s) { return $(s); });
  if (!mounts.some(Boolean)) return;
  var PERM = { "market:read": "Market data", "company:read": "Company research", "portfolio:read": "Read portfolio", "portfolio:write": "Edit portfolio", "profile:read": "Profile", "watchlist:read": "Read watchlist", "watchlist:write": "Edit watchlist" };
  var BTN = "rounded-full bg-panel2 px-3 py-1 text-[12px] text-muted hover:text-ink";
  var INPUT = "w-full rounded-control border border-line bg-bg px-3 py-2.5 text-[13.5px] text-ink placeholder:text-muted3";
  var LOADING = '<p class="px-[18px] py-4 text-[12.5px] text-muted3">Loading…</p>';
  var day = function (s) { return s ? String(s).slice(0, 10) : ""; };
  var words = function (s) { return String(s || "").split(/[\s,]+/).filter(Boolean); };
  var copyBtn = function (v, label) { return '<button type="button" data-copy-text="' + esc(v) + '" class="shrink-0 rounded-full bg-panel2 px-2.5 py-1 text-[12px] text-muted transition-colors hover:text-ink">' + (label || "Copy") + "</button>"; };

  document.addEventListener("click", function (e) {
    var b = e.target.closest("[data-copy-text]");
    if (!b) return;
    var t = b.getAttribute("data-copy-text"), was = b.textContent;
    try { navigator.clipboard.writeText(t).then(function () { b.textContent = "Copied"; setTimeout(function () { b.textContent = was; }, 1800); }); } catch (x) {}
  });

  var viewerP = call("viewer", {}).then(function (v) { return !!(v && v.authenticated); }, function () { return false; });

  /* ---- sign-in prompt (developer dashboard) ---- */
  var si = $("[data-psx-signin]");
  if (si) viewerP.then(function (ok) {
    if (ok) return;
    si.innerHTML = '<div class="flex flex-col gap-3 rounded-card bg-panel p-5"><p class="text-[14px] leading-relaxed text-ink2">Sign in to create API keys and register apps. It takes one click with Google.</p><a href="/api/auth/google?next=' + encodeURIComponent("/developers/dashboard") + '" class="w-fit rounded-control bg-ink px-5 py-3 text-[14px] font-semibold text-bg">Sign in with Google</a></div>';
  });

  /* ---- API keys ---- */
  var kb = $("[data-psx-keys]");
  if (kb) {
    var K = { keys: null, fresh: null, name: "", portfolio: false, write: false, busy: false, err: "", confirm: null, revoking: null, revokeErr: "" };
    var keysView = function () {
      var h = "";
      if (K.fresh) h += '<div class="border-b border-line bg-up/5 px-[18px] py-4"><p class="text-[12.5px] font-semibold text-up">Your new key, shown once</p><p class="pt-1 text-[12px] leading-relaxed text-muted">Copy it now. Only a hash is stored, so this exact value cannot be shown again. If you lose it, revoke the key and create another.</p><div class="mt-2.5 flex items-center gap-2 rounded-full border border-line bg-panel px-3 py-2"><code class="tnum min-w-0 flex-1 truncate text-[12px] text-ink">' + esc(K.fresh.token) + "</code>" + copyBtn(K.fresh.token) + '</div><button type="button" data-k="hide" class="mt-2 text-[12px] text-accent">I have copied it, hide this</button></div>';
      h += '<div class="flex flex-col gap-3 border-b border-line px-[18px] py-4"><div class="flex flex-col gap-2 sm:flex-row sm:items-center"><input data-k="name" value="' + esc(K.name) + '" placeholder="What is this key for? e.g. Claude" maxlength="60" class="min-w-0 flex-1 rounded-full border border-line bg-panel2 px-3 py-2 text-[12.5px] text-ink placeholder:text-muted3 focus:border-accentdeep"><button type="button" data-k="create" ' + (K.busy ? "disabled" : "") + ' class="shrink-0 rounded-full bg-accent px-3.5 py-2 text-[12.5px] font-semibold text-onaccent disabled:cursor-wait disabled:opacity-70">' + (K.busy ? "Creating…" : "Create key") + "</button></div>";
      h += '<label class="flex cursor-pointer items-start gap-2 text-[12px] text-muted"><input type="checkbox" data-k="portfolio" ' + (K.portfolio ? "checked" : "") + ' class="mt-[2px] h-[14px] w-[14px] accent-[var(--color-accent)]"><span>Let this key read my portfolio.<span class="block text-[12px] leading-snug text-muted2">Anyone holding the key, including the assistant provider you paste it into, can then see your holdings and their values. Leave it off for market and company research only.</span></span></label>';
      h += '<label class="flex cursor-pointer items-start gap-2 text-[12px] text-muted"><input type="checkbox" data-k="write" ' + (K.write ? "checked" : "") + ' class="mt-[2px] h-[14px] w-[14px] accent-[var(--color-accent)]"><span>Let this key record transactions for me.<span class="block text-[12px] leading-snug text-muted2">An assistant can then add buys, sells, dividends, bonus issues and splits to your ledger. It still cannot place a real order anywhere; this edits your own book of record only. Implies read access.</span></span></label>';
      h += '<p class="text-[12px] leading-snug text-muted2">Every key can read market data and company research. Nothing here connects to a broker, so no key can move money or place an order.</p>';
      if (K.err) h += '<p role="alert" class="text-[12.5px] text-down">' + esc(K.err) + " Nothing was created; try again, or reload the page if it keeps failing.</p>";
      h += "</div>";
      var active = (K.keys || []).filter(function (k) { return !k.revoked; });
      if (!active.length) return h + '<p class="px-[18px] py-4 text-[12.5px] text-muted3">No active keys yet.</p>';
      h += "<div>" + (K.revokeErr ? '<p role="alert" class="px-[18px] pt-3 text-[12.5px] text-down">' + esc(K.revokeErr) + "</p>" : "");
      active.forEach(function (k) {
        h += '<div class="flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-linesoft px-[18px] py-3 last:border-0"><div class="flex min-w-0 flex-1 flex-col gap-0.5"><span class="truncate text-[12.5px] text-ink">' + esc(k.name) + '</span><span class="tnum text-[11px] text-muted3">' + esc(k.prefix) + "… · created " + day(k.created_at) + (k.last_used_at ? " · last used " + day(k.last_used_at) : " · never used") + '</span></div><div class="flex flex-wrap gap-1.5">';
        (k.permissions || []).forEach(function (p) { h += '<span class="rounded-full border px-2 py-1 text-[11px] leading-none ' + (p === "portfolio:read" ? "border-warn/40 bg-warn/10 text-warn" : "border-line bg-panel2 text-muted2") + '">' + esc(PERM[p] || p) + "</span>"; });
        h += "</div>";
        if (K.confirm === k.id) h += '<span class="flex shrink-0 items-center gap-1.5"><span class="text-[12.5px] text-ink3">Revoke? Anything using it stops working.</span><button type="button" data-k="revoke" data-id="' + esc(k.id) + '" ' + (K.revoking === k.id ? "disabled" : "") + ' class="min-h-[40px] rounded-full bg-down px-3 text-[12.5px] font-semibold text-white disabled:cursor-wait disabled:opacity-70">' + (K.revoking === k.id ? "Revoking…" : "Revoke") + '</button><button type="button" data-k="cancel" class="min-h-[40px] rounded-full border border-line px-3 text-[12.5px] font-semibold text-ink">Cancel</button></span>';
        else h += '<button type="button" data-k="ask" data-id="' + esc(k.id) + '" class="min-h-[40px] shrink-0 rounded-full px-3 text-[12.5px] text-muted transition-colors hover:bg-panel2 hover:text-down">Revoke</button>';
        h += "</div>";
      });
      return h + "</div>";
    };
    var keysPaint = function () { kb.innerHTML = keysView(); };
    var keysLoad = function () { return call("listApiKeys", {}).then(function (r) { K.keys = (r && r.keys) || []; keysPaint(); }).catch(function () { K.keys = K.keys || []; keysPaint(); }); };
    viewerP.then(function (ok) {
      if (!ok) { kb.innerHTML = '<p class="px-[18px] py-4 text-[12.5px] leading-relaxed text-muted">Sign in with Google to create a key. A key is tied to your account, which is how an assistant can read your portfolio rather than only the public market data.</p>'; return; }
      kb.innerHTML = LOADING; keysLoad();
    });
    kb.addEventListener("input", function (e) { if (e.target.getAttribute("data-k") === "name") K.name = e.target.value; });
    kb.addEventListener("change", function (e) {
      var k = e.target.getAttribute("data-k");
      if (k === "portfolio") { K.portfolio = e.target.checked; if (!K.portfolio) K.write = false; }
      if (k === "write") { K.write = e.target.checked; if (K.write) K.portfolio = true; }
      if (k === "portfolio" || k === "write") keysPaint();
    });
    kb.addEventListener("click", function (e) {
      var b = e.target.closest("[data-k]"); if (!b) return;
      var k = b.getAttribute("data-k"), id = b.getAttribute("data-id");
      if (k === "hide") { K.fresh = null; keysPaint(); }
      else if (k === "ask") { K.confirm = id; keysPaint(); }
      else if (k === "cancel") { K.confirm = null; keysPaint(); }
      else if (k === "create") {
        K.err = ""; K.busy = true; keysPaint();
        var perms = ["market:read", "company:read"].concat(K.portfolio || K.write ? ["portfolio:read"] : [], K.write ? ["portfolio:write"] : []);
        call("createApiKey", { name: K.name.trim() || undefined, permissions: perms }).then(function (r) {
          if (r && r.error) K.err = r.error; else { K.fresh = { token: r.token, name: r.name }; K.name = ""; }
        }).catch(function (x) { K.err = x.message || "Could not create the key."; }).then(function () { K.busy = false; return keysLoad(); });
      } else if (k === "revoke") {
        K.revoking = id; K.revokeErr = ""; keysPaint();
        call("revokeApiKey", { id: id }).then(function () { K.confirm = null; }).catch(function () { K.revokeErr = "The key was not revoked: the request failed. Check your connection and try again."; }).then(function () { K.revoking = null; return keysLoad(); });
      }
    });
  }

  /* ---- connected apps (apps the reader approved with Sign in with PSX Lens) ---- */
  var cb = $("[data-psx-connected]");
  if (cb) {
    var C = { apps: null, confirm: null, err: "" };
    var connView = function () {
      if (C.apps == null) return LOADING;
      if (!C.apps.length) return '<p class="px-[18px] py-4 text-[12.5px] leading-relaxed text-muted">No apps connected. When you approve an app or AI with &ldquo;Sign in with PSX Lens&rdquo;, it shows up here and you can disconnect it at any time.</p>';
      var h = '<ul class="flex flex-col">';
      C.apps.forEach(function (a) {
        var perms = (a.permissions || []).filter(function (p) { return p !== "market:read" && p !== "company:read"; }).map(function (p) { return PERM[p] || p; }).join(" · ") || "Market data only";
        h += '<li class="flex flex-col gap-1.5 border-b border-linesoft/60 px-[18px] py-3 last:border-0"><div class="flex items-center justify-between gap-3"><span class="text-[14px] font-semibold text-ink">' + esc(a.name) + "</span>" + (C.confirm === a.client_id ? '<button type="button" data-c="go" data-id="' + esc(a.client_id) + '" class="rounded-full bg-down/15 px-3 py-1 text-[12px] font-semibold text-down">Confirm disconnect</button>' : '<button type="button" data-c="ask" data-id="' + esc(a.client_id) + '" class="' + BTN + '">Disconnect</button>') + '</div><span class="text-[12px] text-muted2">' + esc(perms) + '</span><span class="text-[11.5px] text-muted3">Connected ' + day(a.connected_at) + (a.last_used_at ? " · last used " + day(a.last_used_at) : "") + "</span></li>";
      });
      return h + (C.err ? '<li role="alert" class="px-[18px] py-2 text-[12.5px] text-down">' + esc(C.err) + "</li>" : "") + "</ul>";
    };
    var connPaint = function () { cb.innerHTML = connView(); };
    var connLoad = function () { return call("connectedApps", {}).then(function (r) { C.apps = (r && r.data) || []; connPaint(); }).catch(function () { C.apps = C.apps || []; connPaint(); }); };
    viewerP.then(function (ok) { if (ok) { connPaint(); connLoad(); } });
    cb.addEventListener("click", function (e) {
      var b = e.target.closest("[data-c]"); if (!b) return;
      var id = b.getAttribute("data-id");
      if (b.getAttribute("data-c") === "ask") { C.confirm = id; connPaint(); }
      else call("disconnectApp", { client_id: id }).then(function () { C.confirm = null; C.err = ""; return connLoad(); }).catch(function (x) { C.err = x.message || "Could not disconnect the app."; connPaint(); });
    });
  }

  /* ---- the developer's own apps ---- */
  var ab = $("[data-psx-myapps]");
  if (ab) {
    var A = { apps: null, max: 10, name: "", website: "", uris: "", busy: false, err: "", confirm: null, secrets: {}, rotate: null, google: {}, saved: null, appErr: {} };
    var appKeys = function (a) {
      var id = esc(a.client_id), g = A.google[a.client_id] != null ? A.google[a.client_id] : (a.google_client_ids || []).join("\n");
      var h = '<div class="flex flex-col gap-2.5 rounded-xl bg-panel2/60 p-3"><span class="text-[12.5px] font-semibold text-ink">App users: ' + (a.app_users || 0) + " of " + a.user_limit + "</span>";
      h += '<div class="flex flex-col gap-1"><span class="text-[11.5px] text-muted2">Publishable key: safe inside your mobile or web app</span>' + (a.publishable_key ? '<div class="flex items-center gap-2"><code class="tnum truncate rounded-lg bg-panel2 px-2.5 py-1 text-[12px] text-ink3">' + esc(a.publishable_key) + "</code>" + copyBtn(a.publishable_key) + "</div>" : '<span class="text-[12px] text-muted3">Created when you add a server secret or a Google client id.</span>') + "</div>";
      h += '<div class="flex flex-col gap-1"><span class="text-[11.5px] text-muted2">Server secret: only on a server, never inside an app (optional)</span>';
      if (A.secrets[a.client_id]) h += '<div class="flex flex-col gap-1"><div class="flex items-center gap-2"><code class="tnum break-all rounded-lg bg-panel2 px-2.5 py-1 text-[12px] text-ink">' + esc(A.secrets[a.client_id]) + "</code>" + copyBtn(A.secrets[a.client_id]) + '</div><span class="text-[11.5px] text-warn">Copy it now. It is not shown again.</span></div>';
      else h += '<div class="flex items-center gap-2">' + (a.secret_key_prefix ? '<code class="tnum rounded-lg bg-panel2 px-2.5 py-1 text-[12px] text-muted">' + esc(a.secret_key_prefix) + "…</code>" : "") + '<button type="button" data-a="rotate" data-id="' + id + '" class="' + BTN + '">' + (a.secret_key_prefix ? (A.rotate === a.client_id ? "Confirm: the old secret stops working" : "Replace secret") : "Create server secret") + "</button></div>";
      h += '</div><div class="flex flex-col gap-1"><span class="text-[11.5px] text-muted2">Google client ids, for Google sign-in in your app (one per line)</span><textarea data-a="google" data-id="' + id + '" class="' + INPUT.replace("py-2.5 text-[13.5px]", "py-2 text-[12.5px]") + ' min-h-[54px]" placeholder="1234-abc.apps.googleusercontent.com">' + esc(g) + '</textarea><button type="button" data-a="savegoogle" data-id="' + id + '" class="w-fit ' + BTN + '">' + (A.saved === a.client_id ? "Saved" : "Save Google client ids") + "</button></div>";
      if (A.appErr[a.client_id]) h += '<p role="alert" class="text-[12px] text-down">' + esc(A.appErr[a.client_id]) + "</p>";
      return h + "</div>";
    };
    var appsView = function () {
      var h = '<div class="flex flex-col">';
      if (A.apps == null) h += LOADING;
      if (A.apps && A.apps.length) {
        h += '<ul class="flex flex-col">';
        A.apps.forEach(function (a) {
          var n = a.connected_users || 0, id = esc(a.client_id);
          h += '<li class="flex flex-col gap-2 border-b border-linesoft/60 px-[18px] py-3.5"><div class="flex items-center justify-between gap-3"><span class="text-[14.5px] font-semibold text-ink">' + esc(a.name) + '</span><span class="text-[12px] text-muted2">' + n + (n === 1 ? " user" : " users") + ' connected</span></div><div class="flex items-center gap-2"><code class="tnum truncate rounded-lg bg-panel2 px-2.5 py-1 text-[12px] text-ink3">' + id + "</code>" + copyBtn(a.client_id) + '</div><span class="break-all text-[12px] text-muted2">Returns to: ' + esc((a.redirect_uris || []).join(", ")) + "</span>" + appKeys(a) + '<div class="flex items-center justify-between gap-3"><span class="text-[11.5px] text-muted3">Registered ' + day(a.created_at) + (a.last_used_at ? " · last used " + day(a.last_used_at) : "") + "</span>" + (A.confirm === a.client_id ? '<button type="button" data-a="delete" data-id="' + id + '" class="rounded-full bg-down/15 px-3 py-1 text-[12px] font-semibold text-down">Delete and sign out its ' + n + (n === 1 ? " user" : " users") + "</button>" : '<button type="button" data-a="ask" data-id="' + id + '" class="' + BTN + '">Delete</button>') + "</div></li>";
        });
        h += "</ul>";
      }
      h += '<div class="flex flex-col gap-2.5 px-[18px] py-4"><span class="text-[13px] font-semibold text-ink">Register an app</span><input data-a="name" class="' + INPUT + '" placeholder="App name, shown to people when they sign in" maxlength="60" value="' + esc(A.name) + '"><input data-a="website" class="' + INPUT + '" placeholder="Website (optional), https://myapp.example" value="' + esc(A.website) + '"><textarea data-a="uris" class="' + INPUT + ' min-h-[70px]" placeholder="Return addresses, one per line&#10;https://myapp.example/callback&#10;http://localhost:3000/callback">' + esc(A.uris) + '</textarea><button type="button" data-a="create" ' + (A.busy || !A.name.trim() || !A.uris.trim() ? "disabled" : "") + ' class="w-fit rounded-control bg-ink px-4 py-2.5 text-[13.5px] font-semibold text-bg disabled:opacity-40">' + (A.busy ? "Registering…" : "Register app") + "</button>" + (A.err ? '<p role="alert" class="text-[12.5px] text-down">' + esc(A.err) + "</p>" : "") + '<p class="text-[12px] leading-relaxed text-muted3">You get a client id for Sign in with PSX Lens, and a publishable key so your app can create its own users with no PSX Lens login. Up to ' + A.max + " apps per account.</p></div></div>";
      return h;
    };
    // Typing in the register form must not rebuild it (focus would be lost), so only the list parts repaint.
    var appsPaint = function () {
      var f = document.activeElement, tag = f && f.getAttribute && f.getAttribute("data-a"), pos = f && f.selectionStart;
      ab.innerHTML = appsView();
      if (tag === "name" || tag === "website" || tag === "uris" || tag === "google") {
        var again = tag === "google" ? ab.querySelector('[data-a="google"][data-id="' + (f.getAttribute("data-id") || "") + '"]') : ab.querySelector('[data-a="' + tag + '"]');
        if (again) { again.focus(); try { again.setSelectionRange(pos, pos); } catch (x) {} }
      }
    };
    var appsLoad = function () { return call("myApps", {}).then(function (r) { A.apps = (r && r.data) || []; if (r && r.max) A.max = r.max; appsPaint(); }).catch(function () { A.apps = A.apps || []; appsPaint(); }); };
    viewerP.then(function (ok) { if (ok) { appsPaint(); appsLoad(); } });
    ab.addEventListener("input", function (e) {
      var k = e.target.getAttribute("data-a"), id = e.target.getAttribute("data-id");
      if (k === "name" || k === "website" || k === "uris") { A[k] = e.target.value; var c = ab.querySelector('[data-a="create"]'); if (c) c.disabled = A.busy || !A.name.trim() || !A.uris.trim(); }
      else if (k === "google") { A.google[id] = e.target.value; A.saved = null; }
    });
    ab.addEventListener("click", function (e) {
      var b = e.target.closest("button[data-a]"); if (!b) return;
      var k = b.getAttribute("data-a"), id = b.getAttribute("data-id"), app = (A.apps || []).filter(function (x) { return x.client_id === id; })[0];
      if (k === "ask") { A.confirm = id; appsPaint(); }
      else if (k === "delete") call("deleteApp", { client_id: id }).then(function () { A.confirm = null; return appsLoad(); }).catch(function (x) { A.err = x.message || "Could not delete the app."; appsPaint(); });
      else if (k === "create") {
        A.err = ""; A.busy = true; appsPaint();
        call("createApp", { name: A.name, website: A.website || undefined, redirect_uris: words(A.uris) }).then(function () { A.name = A.website = A.uris = ""; }).catch(function (x) { A.err = x.message || "Could not register the app."; }).then(function () { A.busy = false; return appsLoad(); });
      } else if (k === "rotate") {
        if (app && app.secret_key_prefix && A.rotate !== id) { A.rotate = id; appsPaint(); return; }
        A.appErr[id] = "";
        call("rotateAppSecret", { client_id: id }).then(function (r) { A.secrets[id] = r && r.data && r.data.secret_key || null; A.rotate = null; return appsLoad(); }).catch(function (x) { A.appErr[id] = x.message || "Could not create the secret."; appsPaint(); });
      } else if (k === "savegoogle") {
        A.appErr[id] = "";
        call("setAppGoogleClients", { client_id: id, google_client_ids: words(A.google[id] != null ? A.google[id] : (app && app.google_client_ids || []).join("\n")) }).then(function () { A.saved = id; return appsLoad(); }).catch(function (x) { A.appErr[id] = x.message || "Could not save."; appsPaint(); });
      }
    });
  }
})();

/* Chart hover: a crosshair and tooltip on line plots, a tooltip on bars and waffle squares. Every value is already formatted by the server. */
(function () {
  "use strict";
  var tip = null;
  function tipBox() {
    if (!tip) { tip = document.createElement("div"); tip.style.maxWidth = "260px"; tip.className = "pointer-events-none fixed z-50 hidden min-w-[132px] rounded-control bg-ink px-3 py-2 text-[12px] leading-snug text-bg shadow-lg"; document.body.appendChild(tip); }
    return tip;
  }
  function place(x, y, html) {
    var t = tipBox(); t.innerHTML = html; t.classList.remove("hidden");
    var w = t.offsetWidth, h = t.offsetHeight, left = x + 14, top = y - h - 10;
    if (left + w > window.innerWidth - 8) left = x - w - 14;
    if (top < 8) top = y + 16;
    t.style.left = Math.max(8, left) + "px"; t.style.top = top + "px";
  }
  function hide() { if (tip) tip.classList.add("hidden"); }
  var esc = function (s) { return String(s == null ? "" : s).replace(/[&<>"']/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]; }); };
  var cache = new WeakMap();
  function plotData(box) { var d = cache.get(box); if (!d) { try { d = JSON.parse(box.getAttribute("data-plot")); } catch (e) { d = { p: [] }; } cache.set(box, d); } return d; }
  function ensure(box) {
    var x = box.querySelector("[data-xh]");
    if (!x) {
      x = document.createElement("span"); x.setAttribute("data-xh", ""); x.className = "pointer-events-none absolute inset-y-0 hidden w-px bg-ink/40"; box.appendChild(x);
      var d = document.createElement("span"); d.setAttribute("data-dot", ""); d.className = "pointer-events-none absolute hidden h-[10px] w-[10px] -translate-x-1/2 -translate-y-1/2 rounded-full ring-2 ring-panel"; box.appendChild(d);
    }
    return [x, box.querySelector("[data-dot]")];
  }
  function move(e) {
    var box = e.target.closest && e.target.closest("[data-plot]");
    if (!box) return;
    var d = plotData(box), n = d.p.length; if (!n) return;
    var r = box.getBoundingClientRect(), f = Math.min(Math.max((e.clientX - r.left) / r.width, 0), 1), i = Math.round(f * (n - 1)), p = d.p[i], els = ensure(box);
    els[0].style.left = p[3] + "%"; els[0].classList.remove("hidden");
    els[1].style.left = p[3] + "%"; els[1].style.top = p[4] + "%"; els[1].style.background = d.c; els[1].classList.remove("hidden");
    place(e.clientX, r.top + (p[4] / 100) * r.height,
      '<div class="mb-1 opacity-70">' + esc(p[0]) + '</div><div class="flex items-center gap-2"><span class="h-0 w-3 border-t-2" style="border-color:' + esc(d.c) + '"></span><span class="tnum font-semibold">' + esc(p[1]) + '</span><span class="opacity-70">' + esc(d.n) + "</span></div>" +
      (p[2] ? '<div class="flex items-center gap-2"><span class="h-0 w-3 border-t-2 border-dashed" style="border-color:currentColor"></span><span class="tnum font-semibold">' + esc(p[2]) + '</span><span class="opacity-70">' + esc(d.rn) + "</span></div>" : ""));
  }
  function leave(e) {
    var box = e.target.closest && e.target.closest("[data-plot]");
    if (!box) return;
    box.querySelectorAll("[data-xh],[data-dot]").forEach(function (x) { x.classList.add("hidden"); });
    hide();
  }
  document.addEventListener("pointermove", function (e) {
    if (e.target.closest && e.target.closest("[data-plot]")) return move(e);
    var t = e.target.closest && e.target.closest("[data-tip]");
    if (t) { var parts = t.getAttribute("data-tip").split(" · "); place(e.clientX, e.clientY, parts.length > 1 ? '<div class="mb-1 opacity-70">' + esc(parts[0]) + '</div><div class="tnum font-semibold">' + esc(parts.slice(1).join(" · ")) + "</div>" : '<div class="tnum">' + esc(parts[0]) + "</div>"); }
    else hide();
  });
  document.addEventListener("pointerdown", function (e) { if (e.target.closest && e.target.closest("[data-plot]")) move(e); });
  document.addEventListener("pointerout", function (e) { if (e.target.closest && e.target.closest("[data-plot]") && !(e.relatedTarget && e.relatedTarget.closest && e.relatedTarget.closest("[data-plot]"))) leave(e); });
  document.addEventListener("focusin", function (e) { var t = e.target.closest && e.target.closest("[data-tip]"); if (t) { var r = t.getBoundingClientRect(); place(r.left + r.width / 2, r.top, esc(t.getAttribute("data-tip"))); } });
  document.addEventListener("focusout", hide);
})();

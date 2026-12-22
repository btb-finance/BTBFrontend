// Pages the server marks `public` open from the device at once and are refreshed behind; the open page is then told
// (`btb-fresh`) and shows the new numbers. Pages about a wallet or an account are never `public`, so never kept here.
const V='btb-v3',I='btb-img',P='btb-pages',KEEP=600000;
self.addEventListener('install',e=>{e.waitUntil(caches.open(V).then(c=>c.add('/offline')));self.skipWaiting()});
self.addEventListener('activate',e=>{e.waitUntil(caches.keys().then(k=>Promise.all(k.filter(x=>x!==V&&x!==I).map(x=>caches.delete(x)))).then(()=>self.clients.claim()))});
async function trim(n,max){const c=await caches.open(n),k=await c.keys();if(k.length>max)for(const r of k.slice(0,k.length-Math.floor(max*.8)))await c.delete(r)}

async function fetchPage(r,k,c){
  const x=await fetch(r);
  const html=/text\/html/.test(x.headers.get('content-type')||''),pub=/\bpublic\b/.test(x.headers.get('cache-control')||'');
  if(x.ok&&!x.redirected&&html&&pub){
    const h=new Headers(x.headers);h.set('x-btb-at',String(Date.now()));h.delete('content-encoding');h.delete('content-length');
    await c.put(k,new Response(await x.clone().blob(),{status:200,headers:h}));
    if(Math.random()<.05)trim(P,80);
  }else await c.delete(k);
  return x;
}
async function openPage(e,r,k){
  const c=await caches.open(P),m=await c.match(k),old=m?await m.clone().text():'';
  const f=fetchPage(r,k,c);
  if(m&&Date.now()-Number(m.headers.get('x-btb-at')||0)<KEEP){
    e.waitUntil(f.then(async x=>{const n=await c.match(k);if(!n)return;const t=await n.text();if(t===old)return;for(const w of await self.clients.matchAll({type:'window'}))w.postMessage({t:'btb-fresh',u:k,html:t})}).catch(()=>{}));
    return m;
  }
  try{return await f}catch(_){return m||(r.mode==='navigate'?caches.match('/offline'):Response.error())}
}
self.addEventListener('fetch',e=>{
  const r=e.request;if(r.method!=='GET')return;const u=new URL(r.url);
  if((r.destination==='image'&&u.origin!==location.origin)||(u.origin===location.origin&&/^\/(logo|favicon|home-|assets\/)/.test(u.pathname))){
    e.respondWith(caches.open(I).then(async c=>{const m=await c.match(r);if(m&&/^\/assets\//.test(u.pathname))return m;const f=fetch(r).then(x=>{if(x&&(x.ok||x.type==='opaque')){c.put(r,x.clone());if(Math.random()<.02)trim(I,1500)}return x}).catch(()=>m);return m||f}));
    return;
  }
  if(u.origin!==location.origin)return;
  // The site's own in-page navigation asks with this header; everything else that is not a page goes straight through.
  if(r.mode==='navigate'||r.headers.get('x-btb-page')==='1')e.respondWith(openPage(e,r,u.origin+u.pathname+u.search));
});

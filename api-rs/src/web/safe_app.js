/* BTB opened inside Safe{Wallet} as a Safe App: the page sits in a frame of app.safe.global and the Safe is the wallet.
   Runs before any other script. In a normal tab it only defines __eth and __leave. */
(function(){
var w=window,S='https://app.safe.global',out=false;
/* The wallet of this page: the Safe around it, or the browser's own. Wallet apps on phones give it only to the main page,
   so a side panel takes it from the page it is in. `get` reads one window. */
w.__from=function(get){var x=w,v;for(;;){try{v=get(x)}catch(e){return null}if(v)return v;if(x.parent===x)return null;x=x.parent}};
w.__eth=function(){return w.__from(function(x){return x.__safeEth||x.ethereum})};
/* Opens a page in the main window, also from a side panel. Inside Safe a panel may not move the window around it,
   so that window is asked to move itself. */
w.__move=function(u){setTimeout(function(){location.href=u},0)};
w.__leave=function(u){var x=w;try{while(x.parent!==x&&x.parent.location.href)x=x.parent}catch(e){}(x.__move||w.__move)(u)};
try{void w.top.location.href}catch(e){out=true}
if(!out)return;
/* A browser keeps a cookie inside another site only when it says it belongs to that pair of sites. */
var c=Object.getOwnPropertyDescriptor(Document.prototype,'cookie');
Object.defineProperty(document,'cookie',{configurable:true,get:function(){return c.get.call(document)},set:function(v){c.set.call(document,String(v).replace(/;\s*samesite=\w+/i,'')+'; SameSite=None; Secure; Partitioned')}});
/* A side panel uses the Safe of the page it is in: Safe answers only the frame it opened itself. */
try{if(w.parent.__safeEth){w.__safeEth=w.parent.__safeEth;return}}catch(e){}
var wait={},n=0;
addEventListener('message',function(e){var d=e.data,f=d&&e.origin===S&&wait[d.id];if(!f)return;delete wait[d.id];f(d)});
var ask=function(method,params,ms){return new Promise(function(ok,no){var id='btbw'+(++n),t=setTimeout(function(){delete wait[id];no(new Error('The Safe app did not answer. Reload the page and try again.'))},ms||30000);
 wait[id]=function(d){clearTimeout(t);d.success===false?no(new Error(d.error||'The Safe app refused this.')):ok(d.data)};w.parent.postMessage({id:id,method:method,params:params,env:{sdkVersion:'9.1.0'}},S)})};
var info=function(){return ask('getSafeInfo',{},15000)};
var no=function(t){return Promise.reject(new Error(t))};
w.__safeEth={isSafe:true,request:function(q){var m=q.method,p=q.params||[];
 if(m==='eth_requestAccounts'||m==='eth_accounts')return info().then(function(i){return[i.safeAddress]});
 if(m==='eth_chainId')return info().then(function(i){return'0x'+Number(i.chainId).toString(16)});
 if(m==='wallet_switchEthereumChain')return info().then(function(i){if(Number(i.chainId)!==Number(p[0].chainId))throw new Error('Your Safe is open on another network. Change the network at the top of the Safe app and try again.');return null});
 if(/^(personal_sign|eth_sign)/.test(m))return no('Signing in does not work inside the Safe app. Open btb.finance in a normal tab and connect an owner of the Safe.');
 if(/^(eth_sendTransaction|wallet_)/.test(m))return no('Could not check your Safe just now. Nothing was sent. Try again.');
 return ask('rpcCall',{call:m,params:p})},on:function(){},removeListener:function(){}};
/* Connects by itself. The sign page has its own wallet and stays as it is. */
if(/^\/sign\//.test(location.pathname))return;
var has=function(a){return document.cookie.toLowerCase().indexOf('btb_wallet='+a.toLowerCase())>=0};
info().then(function(i){var a=i&&i.safeAddress;if(!/^0x[0-9a-fA-F]{40}$/.test(a||'')||has(a))return;
 document.cookie='btb_wallet='+a+'; path=/; max-age=31536000; SameSite=Lax';
 if(!has(a)){var t=function(){w.toast&&w.toast('This browser blocks BTB inside the Safe app. Open btb.finance in a normal tab and choose Use a Safe.','err')};document.readyState==='complete'?t():addEventListener('load',t);return}
 if(location.pathname==='/')location.replace('/portfolio');else location.reload()}).catch(function(){});
})();

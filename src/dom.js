// Each document gets a fresh Boa realm. Only the same-origin request primitive is native.
globalThis.window=globalThis;
const logs=[], nodes=[], timers=new Map();
globalThis.console=Object.fromEntries(['log','info','warn','error','debug'].map(k=>[k,(...x)=>{if(logs.length<80)logs.push(x.join(' ').slice(0,512))}]));
globalThis.navigator={userAgent:'Frost'};
globalThis.history={pushState:(_,__,p)=>location.pathname=p,replaceState:(_,__,p)=>location.pathname=p};
globalThis.matchMedia=query=>({
 matches: /prefers-color-scheme:\s*dark/i.test(query)?__dark:
          /prefers-color-scheme:\s*light/i.test(query)?!__dark:false,
 media:query,addEventListener(){},removeEventListener(){}
});
globalThis.Blob=class {};
let nextTimer=0;
function schedule(fn,ms,args,repeat){
 if(typeof fn!=='function'||timers.size>=128)return 0;
 const delay=Math.max(16,Math.min(2147483647,Number(ms)||0));
 timers.set(++nextTimer,{fn,args,due:Date.now()+delay,period:repeat?delay:0});
 return nextTimer
}
globalThis.setTimeout=(fn,ms,...args)=>schedule(fn,ms,args,false);
globalThis.setInterval=(fn,ms,...args)=>schedule(fn,ms,args,true);
globalThis.clearTimeout=globalThis.clearInterval=globalThis.cancelAnimationFrame=id=>{timers.delete(id)};
globalThis.requestAnimationFrame=fn=>setTimeout(()=>fn(Date.now()),16);
globalThis.queueMicrotask=fn=>Promise.resolve().then(fn).catch(console.error);
function runTimers(){
 const now=Date.now();
 for(const [id,t] of [...timers]){
  if(t.due>now||!timers.has(id))continue;
  if(t.period)t.due=now+t.period;else timers.delete(id);
  try{t.fn.apply(window,t.args)}catch(e){console.error(e)}
 }
}
function nextDelay(){
 if(!timers.size)return 0;
 return Math.max(1,Math.min(...[...timers.values()].map(t=>t.due))-Date.now())
}
globalThis.fetch=async (url,opt={})=>{
 let [status,text]=JSON.parse(__request(String(url),opt.method||'GET',opt.body||''));
 if(!status)throw Error('Запрос отклонён');
 return {status,ok:status>=200&&status<300,text:async()=>text,json:async()=>JSON.parse(text)}
};
class Events{
 constructor(){this.listeners=Object.create(null)}
 addEventListener(k,f){(this.listeners[k]??=[]).push(f)}
 removeEventListener(k,f){this.listeners[k]=(this.listeners[k]||[]).filter(x=>x!==f)}
 dispatchEvent(e){
  e.target??=this;e.currentTarget=this;
  for(const f of [...(this.listeners[e.type]||[]),this['on'+e.type]])if(typeof f==='function'){
   try{let r=f.call(this,e);if(r?.catch)r.catch(console.error)}catch(err){console.error(err)}
  }
  if(e.bubbles&&this.parentNode&&!e.stopped)this.parentNode.dispatchEvent(e);
  return !e.defaultPrevented
 }
}
globalThis.Event=class {
 constructor(type,opts={}){this.type=type;this.button=0;Object.assign(this,opts)}
 preventDefault(){this.defaultPrevented=true}
 stopPropagation(){this.stopped=true}
};
const winEvents=new Events();
globalThis.addEventListener=winEvents.addEventListener.bind(winEvents);
globalThis.removeEventListener=winEvents.removeEventListener.bind(winEvents);
class Element extends Events{
 constructor(tag,attrs={},text=''){
  super();this.uid=nodes.push(this)-1;this.tagName=tag.toUpperCase();this.tag=tag;this.attrs=Object.assign(Object.create(null),attrs);
  this.childNodes=[];this.parentNode=null;this.data=text;this.style={};this.value=attrs.value||'';
  this.dataset=Object.create(null);
  for(let k in attrs)if(k.startsWith('data-'))this.dataset[k.slice(5)]=attrs[k];
  this.scrollTop=this.clientHeight=0
 }
 get children(){return this.childNodes.filter(x=>x.tag!=='#text')}
 get firstChild(){return this.childNodes[0]||null}
 get parentElement(){return this.parentNode}
 get textContent(){return this.tag==='#text'?this.data:this.childNodes.map(x=>x.textContent).join('')}
 set textContent(v){this.replaceChildren(String(v??''))}
 get classList(){
  const set=new Set(this.className.split(/\s+/).filter(Boolean)),sync=()=>this.className=[...set].join(' ');
  return {contains:k=>set.has(k),add:(...a)=>{a.forEach(k=>set.add(k));sync()},remove:(...a)=>{a.forEach(k=>set.delete(k));sync()},
  toggle:(k,b=!set.has(k))=>{if(b)set.add(k);else set.delete(k);sync();return b}}
 }
 setAttribute(k,v){this.attrs[k]=String(v)}
 getAttribute(k){return this.attrs[k]??null}
 hasAttribute(k){return k in this.attrs}
 removeAttribute(k){delete this.attrs[k]}
 remove(){if(this.parentNode)this.parentNode.childNodes=this.parentNode.childNodes.filter(x=>x!==this);this.parentNode=null}
 appendChild(x){this.append(x);return x}
 append(...xs){for(let x of xs){
  if(!(x instanceof Element))x=new Element('#text',{},String(x));
  if(x.tag==='#fragment'){this.append(...x.childNodes);continue}
  for(let p=this;p;p=p.parentNode)if(p===x)throw Error('DOM cycle');
  x.remove();x.parentNode=this;this.childNodes.push(x)
 }}
 prepend(...xs){this.replaceChildren(...xs,...this.childNodes)}
 replaceChildren(...xs){for(let n of this.childNodes)n.parentNode=null;this.childNodes=[];this.append(...xs)}
 matches(s){
  if(!s||this.tag.startsWith('#'))return false;
  let tag=s.match(/^[\w-]+/);if(tag&&tag[0]!==this.tag)return false;
  for(const m of s.matchAll(/([.#])([\w-]+)|\[([\w-]+)(?:=["']?([^"'\]]*)["']?)?\]/g)){
   if(m[1]==='#'?this.id!==m[2]:m[1]==='.'?!this.classList.contains(m[2]):!this.hasAttribute(m[3])||(m[4]!=null&&this.attrs[m[3]]!==m[4]))return false
  }
  return !s.includes(':')
 }
 closest(s){for(let p=this;p;p=p.parentNode)if(p.matches(s))return p;return null}
 querySelectorAll(s){
  const paths=s.split(',').map(p=>p.trim().split(/\s+/)),out=[];
  const walk=n=>{for(let x of n.children){
   if(paths.some(a=>{let i=a.length-1,p=x;if(!p.matches(a[i]))return false;while(i>0){p=p.parentNode?.closest(a[--i]);if(!p)return false}return true}))out.push(x);
   walk(x)
  }};walk(this);return out
 }
 querySelector(s){return this.querySelectorAll(s)[0]||null}
 get scrollHeight(){return this.childNodes.length}
 focus(){}
 scrollTo(pos,y){
  this.scrollTop=Number(typeof pos==='object'?pos.top:y)||0;
  this.followEnd=this.scrollTop>0&&this.scrollTop>=this.scrollHeight;
 }
 scrollIntoView(){if(this.parentNode)this.parentNode.followEnd=true}
 requestSubmit(){this.dispatchEvent(new Event('submit',{bubbles:true}))}
 click(){if(!this.disabled&&this.dispatchEvent(new Event('click',{bubbles:true}))&&this.tag==='button'&&this.attrs.type!=='button')this.closest('form')?.requestSubmit()}
}
for(let [key,k] of Object.entries({id:'id',href:'href',className:'class',src:'src',type:'type'}))
 Object.defineProperty(Element.prototype,key,{get(){return this.attrs[k]||''},set(v){this.setAttribute(k,v)}});
for(let k of ['hidden','disabled','checked'])Object.defineProperty(Element.prototype,k,{get(){return this.hasAttribute(k)},set(v){if(v)this.setAttribute(k,'');else this.removeAttribute(k)}});
const document=globalThis.document=new Element('#document');
Object.defineProperty(document,'cookie',{
 get(){return __cookie()},set(v){__cookie(String(v))}
});
Object.assign(document,{createElement:t=>new Element(t),createElementNS:(_,t)=>new Element(t),createTextNode:s=>new Element('#text',{},s),
 createDocumentFragment:()=>new Element('#fragment'),getElementById:id=>document.querySelector('#'+id)});
function init(tree,loc){
 globalThis.location=loc;
 for(const [parent,tag,attrs,text] of tree)nodes[parent].append(new Element(tag,attrs,text));
 document.body=document.querySelector('body');document.documentElement=document.querySelector('html');
 document.title=document.querySelector('title')?.textContent||'';
 for(let f of document.querySelectorAll('form'))for(let n of f.querySelectorAll('[name]'))if(!(n.attrs.name in f))f[n.attrs.name]=n;
}
function action(id,fields){
 for(const [k,v] of Object.entries(fields)){
  let n=nodes[k];if(n&&n.value!==v){n.value=v;n.dispatchEvent(new Event('input',{bubbles:true}))}
 }
 nodes[id]?.click()
}
function snapshot(){
 let out=[];
 function walk(n,parent){
  if(n.tag==='#text'){out.push([parent,n.tag,{},n.data]);return}
  if(['style','script','head','template','noscript'].includes(n.tag))return;
  let a={...n.attrs,'data-frost':String(n.uid)};
  if(n.tag==='input'||n.tag==='textarea')a.value=n.value;
  if(n.followEnd)a['data-frost-end']='1';
  a.style=(a.style||'')+';'+Object.entries(n.style).map(([k,v])=>k.replace(/[A-Z]/g,c=>'-'+c.toLowerCase())+':'+v).join(';');
  if(n.tag==='video'){
   a.src=a.src||n.querySelector('source')?.src||'';
   out.push([parent,n.tag,a,'']);return
  }
  if(n.tag==='svg'||n.tag==='canvas'){
   const data=graphic(n);
   if(data.length<=262144)out.push([parent,n.tag,a,data]);
   return
  }
  let i=out.push([parent,n.tag,a,'']);
  for(let x of n.childNodes)walk(x,i)
 }
 walk(document.body,0);
 return JSON.stringify([document.title,out,logs.splice(0),nextDelay()])
}
globalThis.Image=class extends Element {constructor(){super('img')}};
Date.prototype.toLocaleDateString??=function(){return this.toDateString()};
const originalTime=Date.prototype.toLocaleTimeString;
Date.prototype.toLocaleTimeString=function(locale,opts){
 if(opts?.hour==='2-digit'&&opts?.minute==='2-digit'&&!opts.second&&!opts.timeZone)
  return [this.getHours(),this.getMinutes()].map(x=>String(x).padStart(2,'0')).join(':');
 return originalTime?originalTime.call(this,locale,opts):this.toTimeString()
};
String.prototype.localeCompare??=function(s){return this<s?-1:this>s?1:0};
Object.defineProperty(Element.prototype,'innerHTML',{
 set(v){
  const indexed=[this];this.replaceChildren();
  for(const [p,t,a,text] of JSON.parse(__fragment(String(v)))){
   const n=new Element(t,a,text);indexed[p].append(n);indexed.push(n)
  }
 },
 get(){
  const esc=s=>s.replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;');
  return this.childNodes.map(n=>n.tag==='#text'?esc(n.data):'<'+n.tag+Object.entries(n.attrs).map(([k,v])=>' '+k+'="'+esc(v)+'"').join('')+'>'+n.innerHTML+'</'+n.tag+'>').join('')
 }
});

let liveSource=null, streamSequence=0;
globalThis.EventSource=class extends Events {
 static CONNECTING=0; static OPEN=1; static CLOSED=2;
 CONNECTING=0; OPEN=1; CLOSED=2;
 constructor(url){
  super();
  if(liveSource)throw Error('Frost: один EventSource на документ');
  this.url=String(url);this.readyState=0;this.serial=++streamSequence;
  liveSource=this
 }
 close(){this.readyState=2;if(liveSource===this)liveSource=null}
};
function streamEvents(batch){
 for(const [serial,kind,type,data,lastEventId] of batch){
  const source=liveSource;
  if(!source||source.serial!==serial)continue;
  if(kind==='closed')source.close();
  else if(kind!=='data')source.readyState=kind==='open'?1:0;
  let e=new Event(type);
  if(kind==='data')Object.assign(e,{data,lastEventId,origin:location.origin});
  source.dispatchEvent(e)
 }
}

let liveSocket=null, socketSequence=0;
globalThis.WebSocket=class extends Events{
 static CONNECTING=0;static OPEN=1;static CLOSING=2;static CLOSED=3;
 CONNECTING=0;OPEN=1;CLOSING=2;CLOSED=3;
 constructor(url,protocols){
  super();
  if(liveSocket||protocols?.length)throw Error('Frost: один WebSocket без подпротокола');
  this.url=String(url);this.serial=++socketSequence;this.readyState=0;this.out=[];
  liveSocket=this
 }
 send(data){
  if(this.readyState!==1||typeof data!=='string'||this.out.length>=31)throw Error('WebSocket: send');
  this.out.push(data)
 }
 close(){if(this.readyState<2){this.readyState=2;this.out.push(null)}}
};
function socketEvents(batch){
 for(const [id,type,data] of batch){
  const s=liveSocket;
  if(!s||s.serial!==id)continue;
  if(type==='open'){if(s.readyState===2)continue;s.readyState=1}
  if(type==='close'){s.readyState=3;liveSocket=null}
  s.dispatchEvent(new Event(type,{data,origin:location.origin}))
 }
}

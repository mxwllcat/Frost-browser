// Each document gets a fresh Boa realm. HTTP requests are subject to the native origin policy.
globalThis.window=globalThis;
globalThis.self=globalThis;
const logs=[], nodes=[], timers=new Map();
// Boa keeps the backtrace separately from Error.toString(). Capture it before
// serializing the console entry, including failures caught by DOM callbacks.
function consoleValue(value){
 try{
  const message=String(value);
  if(value instanceof Error){
   const stack=value.stack;
   if(typeof stack==='string'&&stack)return message+'\n'+stack.trimEnd()
  }
  return message
 }catch{return '[unprintable value]'}
}
globalThis.console=Object.fromEntries(['log','info','warn','error','debug'].map(k=>[k,(...args)=>{
 if(logs.length<80)logs.push(args.map(consoleValue).join(' ').slice(0,4096))
}]));
const reportFault=globalThis.__traceFault;
function callbackError(stage,err){
 reportFault?.(stage,err);
 console.error(err)
}
globalThis.navigator={userAgent:'Frost/0.1'};
const preferredLanguages=Object.freeze(['ru-RU','ru','en-US','en']);
Object.defineProperties(navigator,{
 onLine:{enumerable:true,get:()=>__online},
 language:{enumerable:true,get:()=>preferredLanguages[0]},
 languages:{enumerable:true,get:()=>preferredLanguages}
});
const base64Digits='ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
globalThis.btoa=function btoa(value){
 const s=String(value),out=[];
 for(let i=0;i<s.length;i+=3){
  const a=s.charCodeAt(i),b=s.charCodeAt(i+1),c=s.charCodeAt(i+2);
  if(a>255||b>255||c>255)throw new DOMException('Expected byte string','InvalidCharacterError');
  out.push(base64Digits[a>>2],base64Digits[(a&3)<<4|b>>4],
   i+1<s.length?base64Digits[(b&15)<<2|c>>6]:'=',i+2<s.length?base64Digits[c&63]:'=')
 }
 return out.join('')
};
globalThis.atob=function atob(value){
 let s=String(value).replace(/[\t\n\f\r ]/g,'');
 if(s.length%4===0)s=s.replace(/={1,2}$/,'');
 if(s.length%4===1||/[^a-zA-Z0-9+/]/.test(s))throw new DOMException('Invalid base64','InvalidCharacterError');
 const out=[];
 let bits=0,buf=0;
 for(let i=0;i<s.length;i++){
  buf=buf<<6|base64Digits.indexOf(s[i]);bits+=6;
  if(bits>=8){bits-=8;out.push(String.fromCharCode(buf>>bits&255))}
 }
 return out.join('')
};
// Use the same URL parser for DOM properties and network requests.
const urlParts=new WeakMap(), queryLists=new WeakMap(), queryOwners=new WeakMap();
function changeState(state,replace,path){
 if(path!=null){
  const next=new URL(path,document.baseURI);
  if(next.origin!==location.origin)throw new DOMException('Cross-origin history URL','SecurityError');
  Object.assign(location,urlParts.get(next));
  document.URL=document.baseURI=next.href
 }
 history.state=state;
 if(!replace)history.length++
}
globalThis.history={state:null,length:1,pushState:(s,_,p)=>changeState(s,false,p),replaceState:(s,_,p)=>changeState(s,true,p)};
function updateURL(obj,raw){
 if(!raw)throw TypeError('Invalid URL');
 const parts=JSON.parse(raw);
 urlParts.set(obj,parts);
 if(obj.searchParams)queryLists.set(obj.searchParams,JSON.parse(__url(parts.search.slice(1),'decode')))
}
function queryChanged(params){
 const obj=queryOwners.get(params);
 if(obj)urlParts.set(obj,JSON.parse(__url(obj.href,'search',String(params))))
}
globalThis.URLSearchParams=class {
 constructor(input=''){
  let pairs;
  if(input!==null&&typeof input==='object'){
   const entries=input[Symbol.iterator]?input:Object.entries(input);
   pairs=Array.from(entries,p=>{
    const pair=Array.from(p,String);
    if(pair.length!==2)throw TypeError('Expected key/value pair');
    return pair
   })
  }else pairs=JSON.parse(__url(String(input).replace(/^\?/,''),'decode'));
  queryLists.set(this,pairs)
 }
 get size(){return queryLists.get(this).length}
 get(k){return queryLists.get(this).find(p=>p[0]===String(k))?.[1]??null}
 getAll(k){return queryLists.get(this).filter(p=>p[0]===String(k)).map(p=>p[1])}
 has(k,v){return queryLists.get(this).some(p=>p[0]===String(k)&&(v===undefined||p[1]===String(v)))}
 append(k,v){queryLists.get(this).push([String(k),String(v)]);queryChanged(this)}
 delete(k,v){queryLists.set(this,queryLists.get(this).filter(p=>p[0]!==String(k)||(v!==undefined&&p[1]!==String(v))));queryChanged(this)}
 set(k,v){
  k=String(k);v=String(v);
  let found=false;
  const list=queryLists.get(this).filter(p=>{
   if(p[0]!==k)return true;
   if(found)return false;
   p[1]=v;found=true;return true
  });
  if(!found)list.push([k,v]);
  queryLists.set(this,list);queryChanged(this)
 }
 sort(){queryLists.get(this).sort(([a],[b])=>a<b?-1:a>b?1:0);queryChanged(this)}
 *entries(){for(let i=0;i<this.size;i++)yield [...queryLists.get(this)[i]]}
 *keys(){for(const [k] of this)yield k}
 *values(){for(const [,v] of this)yield v}
 [Symbol.iterator](){return this.entries()}
 forEach(fn,ctx){for(const [k,v] of this)fn.call(ctx,v,k,this)}
 toString(){return __url(JSON.stringify(queryLists.get(this)),'encode')}
};
globalThis.URL=class {
 constructor(input,base){
  const params=new URLSearchParams();
  Object.defineProperty(this,'searchParams',{value:params});queryOwners.set(params,this);
  updateURL(this,base===undefined?__url(String(input)):__url(String(input),'base',String(base)))
 }
 static canParse(...args){return URL.parse(...args)!==null}
 static parse(...args){try{return new URL(...args)}catch{return null}}
 get origin(){return urlParts.get(this).origin}
 toString(){return this.href}
 toJSON(){return this.href}
};
for(const part of ['href','protocol','username','password','host','hostname','port','pathname','search','hash'])
 Object.defineProperty(URL.prototype,part,{enumerable:true,configurable:true,
  get(){return urlParts.get(this)[part]},
  set(v){updateURL(this,part==='href'?__url(String(v)):__url(this.href,part,String(v)))}
 });
const blobBytes=new WeakMap();
globalThis.Blob=class Blob{
 constructor(parts=[],options={}){
  const chunks=Array.from(parts,part=>{
   if(blobBytes.has(part))return blobBytes.get(part);
   if(ArrayBuffer.isView(part))return new Uint8Array(part.buffer,part.byteOffset,part.byteLength);
   if(part instanceof ArrayBuffer)return new Uint8Array(part);
   return new TextEncoder().encode(String(part))
  });
  const bytes=new Uint8Array(chunks.reduce((size,chunk)=>size+chunk.length,0));
  let offset=0;
  for(const chunk of chunks){bytes.set(chunk,offset);offset+=chunk.length}
  blobBytes.set(this,bytes);
  const type=String(options?.type??'');
  Object.defineProperty(this,'type',{value:/^[ -~]*$/.test(type)?type.toLowerCase():''})
 }
 get size(){return blobBytes.get(this).length}
 async arrayBuffer(){return blobBytes.get(this).slice().buffer}
 async text(){return new TextDecoder().decode(blobBytes.get(this))}
};
let nextTimer=0,timerOverflow=false;
function schedule(fn,ms,args,repeat){
 if(typeof fn!=='function')return 0;
 // An initialization burst must not silently lose the tasks that resolve
 // promises. Keep a separate resource bound from the per-paint time slice.
 if(timers.size>=1024){
  if(!timerOverflow)console.warn('Timer queue full');
  timerOverflow=true;return 0
 }
 const delay=Math.max(16,Math.min(2147483647,Number(ms)||0));
 timers.set(++nextTimer,{fn,args,due:Date.now()+delay,period:repeat?delay:0});
 return nextTimer
}
globalThis.setTimeout=(fn,ms,...args)=>schedule(fn,ms,args,false);
globalThis.setInterval=(fn,ms,...args)=>schedule(fn,ms,args,true);
globalThis.clearTimeout=globalThis.clearInterval=globalThis.cancelAnimationFrame=id=>{timers.delete(id)};
globalThis.requestAnimationFrame=fn=>__motion?setTimeout(()=>fn(performance.now()),16):0;
globalThis.queueMicrotask=fn=>Promise.resolve().then(fn).catch(err=>callbackError(4,err));
function dueTimers(){
 const now=Date.now();
 return JSON.stringify([...timers].filter(([,t])=>t.due<=now)
  .sort((a,b)=>a[1].due-b[1].due).map(([id])=>id))
}
function runTimer(id){
 const t=timers.get(id);
 if(!t)return;
 if(t.period)t.due=Date.now()+t.period;else timers.delete(id);
 try{t.fn.apply(window,t.args)}catch(e){callbackError(1,e)}
}
function nextDelay(){
 if(externalQueue.length||waitingFetch.length)return 1;
 if(!timers.size)return 0;
 return Math.max(1,Math.min(...[...timers.values()].map(t=>t.due))-Date.now())
}
globalThis.Headers=class Headers{
 #entries=new Map();
 constructor(init={}){
  for(const [name,value] of (init?.[Symbol.iterator]?init:Object.entries(init)))this.append(name,value)
 }
 #key(name){
  const key=String(name).toLowerCase();
  if(!/^[a-z0-9!#$%&'*+.^_|~-]+$/.test(key))throw TypeError('Invalid header name');
  return key
 }
 get(name){return this.#entries.get(this.#key(name))??null}
 has(name){return this.#entries.has(this.#key(name))}
 set(name,value){
  value=String(value).trim();
  if(/[\0\r\n]/.test(value))throw TypeError('Invalid header value');
  this.#entries.set(this.#key(name),value)
 }
 append(name,value){
  const old=this.get(name);
  this.set(name,old===null?value:old+', '+value)
 }
 delete(name){this.#entries.delete(this.#key(name))}
 keys(){return this.#entries.keys()}
 values(){return this.#entries.values()}
 entries(){return this.#entries.entries()}
 [Symbol.iterator](){return this.entries()}
 forEach(fn,arg){for(const [k,v] of this)fn.call(arg,v,k,this)}
};
// Expose a buffered network response through the same stream reader as
// document streams. Taking the first chunk transfers ownership to the reader.
const streamRead=new WeakMap();
const networkBody=Symbol();
globalThis.Response=class Response{
 #text;#used=false;#stream=null;#shared=false;
 constructor(body=null,init={}){
  const status=Number(init.status??200);
  if(!Number.isInteger(status)||status<200||status>599)throw RangeError('Invalid response status');
  if(body!=null&&[204,205,304].includes(status))throw TypeError('Unexpected response body');
  this.#text=init[networkBody]?body:body==null?null:body instanceof Uint8Array?body.slice():body instanceof ArrayBuffer?new Uint8Array(body.slice(0)):String(body);
  this.status=status;this.statusText=String(init.statusText??'');this.url='';
  this.headers=new Headers(init.headers);
  if(typeof body==='string'&&!this.headers.has('content-type'))this.headers.set('content-type','text/plain;charset=UTF-8')
 }
 get ok(){return this.status>=200&&this.status<300}
 get bodyUsed(){return this.#used}
 get body(){
  if(!this.#stream&&this.#text!==null){
   const bytes=typeof this.#text==='string'?new TextEncoder().encode(this.#text):this.#shared?this.#text.slice():this.#text;
   this.#stream=new ReadableStream({start(sink){
    if(bytes.length)sink.enqueue(bytes);
    sink.close()
   }});
   streamRead.set(this.#stream,()=>{this.#used=true;this.#text=null})
  }
  return this.#stream
 }
 #check(){
  if(this.#used||this.#stream?.locked)throw TypeError('Body already consumed or locked')
 }
 clone(){
  this.#check();
  const copy=new Response(null,this);
  copy.#text=this.#text;
  if(this.#text instanceof Uint8Array)this.#shared=copy.#shared=true;
  copy.url=this.url;
  return copy
 }
 async arrayBuffer(){
  this.#check();
  if(this.#stream){
   const reader=this.#stream.getReader();
   const first=await reader.read();
   await reader.read();
   return first.done?new ArrayBuffer(0):first.value.buffer
  }
  if(this.#text===null)return new ArrayBuffer(0);
  this.#used=true;
  const bytes=this.#text;
  this.#text=null;
  return typeof bytes==='string'?new TextEncoder().encode(bytes).buffer:this.#shared?bytes.slice().buffer:bytes.buffer
 }
 async text(){
  this.#check();
  if(!this.#stream&&typeof this.#text==='string'){
   const text=this.#text;this.#text=null;this.#used=true;return text
  }
  if(!this.#stream&&this.#text instanceof Uint8Array){
   const buffer=this.#text.buffer;this.#text=null;this.#used=true;
   return __responseText(buffer)
  }
  return __responseText(await this.arrayBuffer())
 }
 async json(){return JSON.parse(await this.text())}
};
function requestBody(body){
 if(blobBytes.has(body))return blobBytes.get(body).buffer;
 if(ArrayBuffer.isView(body))return body.byteOffset===0&&body.byteLength===body.buffer.byteLength
  ?body.buffer:body.buffer.slice(body.byteOffset,body.byteOffset+body.byteLength);
 return body instanceof ArrayBuffer?body:String(body??'')
}
// The native transport accepts at most 64 KiB. Read byte streams before
// entering curl and never submit a partial body on failure or cancellation.
async function readUpload(stream,signal){
 const reader=stream.getReader();
 const cancel=()=>reader.cancel(signal.reason).catch(()=>{});
 signal.addEventListener('abort',cancel,{once:true});
 try{
  const bytes=new Uint8Array(65536);
  let size=0;
  for(;;){
   const {done,value}=await reader.read();
   signal.throwIfAborted();
   if(done)return bytes.slice(0,size).buffer;
   if(!(value instanceof Uint8Array)||value.length>bytes.length-size){
    cancel();
    throw TypeError('Expected a byte stream of at most 65536 bytes')
   }
   bytes.set(value,size);
   size+=value.length
  }
 }finally{
  signal.removeEventListener('abort',cancel);
  reader.releaseLock()
 }
}
// Fetch and cloning read the request's internal state, even when a
// script shadows a Web IDL getter on the wrapper with an own property.
const requestState=new WeakMap();
const NativeRequest=globalThis.Request=class Request{
 constructor(input,init={}){
  const source=requestState.get(input);
  if(init.body==null&&source?.bodyUsed)throw TypeError('Request body already consumed');
  const state={};
  state.url=new URL(source?.url??input,document.baseURI).href;
  state.method=String(init.method??source?.method??'GET').toUpperCase();
  state.signal=init.signal??source?.signal??new AbortController().signal;
  state.mode=init.mode??source?.mode??'cors';
  state.credentials=init.credentials??source?.credentials??'same-origin';
  state.headers=new Headers(init.headers??source?.headers);
  state.body=init.body??source?.body??null;
  state.duplex='half';
  state.bodyUsed=false;
  if(blobBytes.has(state.body)&&state.body.type&&!state.headers.has('content-type'))
   state.headers.set('content-type',state.body.type);
  if(['GET','HEAD'].includes(state.method)&&state.body!=null)throw TypeError('Unexpected request body');
  if(state.body instanceof ReadableStream){
   if(state.body.locked||init.keepalive||!['same-origin','cors'].includes(state.mode))
    throw TypeError('Invalid stream request');
   if(init.body!=null&&init.duplex!=='half')throw TypeError('Stream uploads require duplex half')
  }
  requestState.set(this,state);
 }
 clone(){return new NativeRequest(this)}
};
for(const name of ['url','method','headers','mode','credentials','body','signal','duplex','bodyUsed'])
 Object.defineProperty(NativeRequest.prototype,name,{enumerable:true,configurable:true,get(){
  const state=requestState.get(this);
  if(!state)throw TypeError('Expected Request');
  return state[name]
 }});
function dataResponse(href){
 const url=href.split('#',1)[0],comma=url.indexOf(',');
 if(comma<0||url.length>2097152)throw TypeError('Invalid or oversized data URL');
 const descriptor=url.slice(5,comma).trim();
 const encoded=/; *base64$/i.test(descriptor);
 let mime=descriptor.replace(/; *base64$/i,'').trim();
 if(mime.startsWith(';'))mime='text/plain'+mime;
 if(!mime.includes('/'))mime='text/plain;charset=US-ASCII';
 const raw=url.slice(comma+1),bytes=new TextEncoder().encode(raw);
 let n=0;
 for(let i=0;i<bytes.length;i++){
  if(bytes[i]===37&&/^[a-f0-9]{2}$/i.test(raw.slice(i+1,i+3))){
   bytes[n++]=parseInt(raw.slice(i+1,i+3),16);i+=2
  }else bytes[n++]=bytes[i]
 }
 // A Response may hand the entire backing buffer to arrayBuffer().
 // Bytes left over from percent-decoding are not part of the body.
 let body=n===bytes.length?bytes:bytes.slice(0,n);
 if(encoded){
  try{
   const decoded=atob(new TextDecoder().decode(body));
   body=new Uint8Array(decoded.length);
   for(let i=0;i<decoded.length;i++)body[i]=decoded.charCodeAt(i)
  }catch{throw TypeError('Invalid data URL encoding')}
 }
 if(body.length>1048576)throw TypeError('Data URL exceeds response limit');
 const reply=new Response(body,{headers:{'Content-Type':mime},[networkBody]:true});
 reply.url=href;
 return reply
}
// Retain only small GET descriptors. Drain in FIFO order on background
// ticks, reserving most of each tick for new work and event handlers.
const waitingFetch=[];
function drainFetch(){
 for(let n=0;n<3&&waitingFetch.length;n++){
  const {args,signal,resolve,reject}=waitingFetch[0];
  try{
   signal.throwIfAborted();
   const raw=__request(...args,true);
   if(raw===null)return;
   resolve(raw)
  }catch(error){reject(error)}
  waitingFetch.shift()
 }
}
globalThis.fetch=async (input,opt={})=>{
 const req=requestState.get(new NativeRequest(input,opt));
 req.signal.throwIfAborted();
 if(req.body!=null&&opt.body==null&&requestState.has(input))
  requestState.get(input).bodyUsed=true;
 if(req.url.startsWith('data:'))return dataResponse(req.url);
 const cors=req.mode==='cors'?(req.credentials==='include'?'include':'cors'):'';
 const fields=[...req.headers];
 if(typeof req.body==='string'&&!fields.some(([name])=>String(name).toLowerCase()==='content-type'))
  fields.push(['Content-Type','text/plain;charset=UTF-8']);
 const payload=req.body instanceof ReadableStream?await readUpload(req.body,req.signal):requestBody(req.body);
 req.signal.throwIfAborted();
 const args=[req.url,req.method,payload,cors,JSON.stringify(fields.map(([k,v])=>[String(k),String(v)]))];
 let raw=__request(...args,true);
 if(raw===null){
  if(waitingFetch.length>=96||req.url.length>8192||args[4].length>4096)throw TypeError('Fetch queue full');
  raw=await new Promise((resolve,reject)=>waitingFetch.push({args,signal:req.signal,resolve,reject}));
 }
 const [status,text,meta='[]']=raw??[];
 if(!status)throw TypeError('Запрос отклонён');
 const reply=new Response(req.method==='HEAD'||[204,205,304].includes(status)?null:text,{status,headers:JSON.parse(meta),[networkBody]:true});
 reply.url=req.url;
 return reply
};
const eventListeners=new WeakMap(),dispatchPaths=new WeakMap();
class Events{
 constructor(){eventListeners.set(this,Object.create(null))}
 addEventListener(k,f,options){
  if(typeof f!=='function'&&(!f||typeof f!=='object'))return;
  const capture=typeof options==='boolean'?options:!!options?.capture;
  const list=eventListeners.get(this)[k]??=[];
  if(list.some(l=>l.fn===f&&l.capture===capture))return;
  const signal=options?.signal;
  if(signal?.aborted)return;
  const listener={fn:f,capture,once:!!options?.once};
  if(signal){
   const state=abortState.get(signal);
   if(!state)throw TypeError('Expected AbortSignal');
   const cancel=()=>this.removeEventListener(k,f,capture);
   state.cleanup.add(cancel);
   listener.detach=()=>state.cleanup.delete(cancel)
  }
  list.push(listener)
 }
 removeEventListener(k,f,options){
  const capture=typeof options==='boolean'?options:!!options?.capture;
  eventListeners.get(this)[k]=(eventListeners.get(this)[k]||[]).filter(l=>{
   if(l.fn!==f||l.capture!==capture)return true;
   l.removed=true;l.detach?.();return false
  })
 }
 dispatchEvent(e){
  if(dispatchPaths.has(e))throw new DOMException('Event is being dispatched','InvalidStateError');
  // Freeze the path before callbacks move nodes or detach a shadow host.
  const path=[];
  let target=this;
  for(let n=this;n;){
   path.push({node:n,target});
   if(n._parent)n=n._parent;
   else if(e.composed&&shadowHosts.has(n))n=target=shadowHosts.get(n);
   else if(n===document&&e.type!=='load')n=window;
   else break
  }
  dispatchPaths.set(e,path);
  const invoke=(entry,capture,phase)=>{
   const {node,target}=entry;
   e.target=target;e.currentTarget=node;e.eventPhase=phase;
   const handlers=[...(eventListeners.get(node)?.[e.type]??[])];
   if(!capture)handlers.push({fn:node['on'+e.type],capture:false});
   for(const l of handlers){
    if(e.immediate)break;
    if(l.removed||l.capture!==capture||!l.fn)continue;
    if(l.once)Events.prototype.removeEventListener.call(node,e.type,l.fn,capture);
    try{
     const r=typeof l.fn==='function'?l.fn.call(node,e):l.fn.handleEvent(e);
     if(r?.catch)r.catch(err=>callbackError(2,err))
    }catch(err){callbackError(2,err)}
   }
  };
  try{
   for(let i=path.length-1;i>0&&!e.stopped;i--)invoke(path[i],true,1);
   if(!e.stopped){
    invoke(path[0],true,2);
    if(!e.immediate)invoke(path[0],false,2)
   }
   if(e.bubbles)for(let i=1;i<path.length&&!e.stopped;i++)invoke(path[i],false,3);
   return !e.defaultPrevented
  }finally{
   e.currentTarget=null;e.eventPhase=0;e.target=target;
   e.stopped=e.immediate=false;
   dispatchPaths.delete(e)
  }
 }
}
globalThis.MediaQueryList=class MediaQueryList extends Events{
 constructor(query){super();Object.defineProperty(this,'media',{value:String(query)})}
 get matches(){return __matchMedia(this.media)}
 addListener(fn){this.addEventListener('change',fn)}
 removeListener(fn){this.removeEventListener('change',fn)}
};
globalThis.matchMedia=query=>new MediaQueryList(query);
globalThis.Event=class {
 constructor(type,opts={}){this.type=type;this.button=0;Object.assign(this,opts)}
 preventDefault(){this.defaultPrevented=true}
 stopPropagation(){this.stopped=true}
 stopImmediatePropagation(){this.stopped=this.immediate=true}
 composedPath(){return (dispatchPaths.get(this)??[]).map(entry=>entry.node)}
};
globalThis.DOMException=class DOMException extends Error{
 constructor(message='',name='Error'){super(String(message));this.name=String(name)}
 get code(){return ({NotSupportedError:9,InvalidStateError:11,AbortError:20,TimeoutError:23})[this.name]??0}
};
const abortState=new WeakMap();
function makeSignal(){
 const signal=new Events();
 Object.setPrototypeOf(signal,AbortSignal.prototype);
 abortState.set(signal,{aborted:false,reason:undefined,cleanup:new Set()});
 return signal
}
function abortSignal(signal,reason=new DOMException('Operation aborted','AbortError')){
 const state=abortState.get(signal);
 if(state.aborted)return;
 state.aborted=true;state.reason=reason;
 for(const fn of state.cleanup)fn();
 state.cleanup.clear();
 signal.dispatchEvent(new Event('abort'))
}
globalThis.AbortSignal=class AbortSignal extends Events{
 constructor(){throw TypeError('Illegal constructor')}
 get aborted(){return abortState.get(this).aborted}
 get reason(){return abortState.get(this).reason}
 throwIfAborted(){if(this.aborted)throw this.reason}
 static abort(reason){const signal=makeSignal();abortSignal(signal,reason);return signal}
 static timeout(ms){
  ms=Number(ms);
  if(!Number.isFinite(ms)||ms<0)throw TypeError('Invalid timeout');
  const signal=makeSignal();
  setTimeout(()=>abortSignal(signal,new DOMException('Timed out','TimeoutError')),ms);
  return signal
 }
 static any(signals){
  const list=Array.from(signals);
  if(list.some(s=>!abortState.has(s)))throw TypeError('Expected AbortSignal');
  const signal=makeSignal(),first=list.find(s=>s.aborted);
  if(first)abortSignal(signal,first.reason);
  else for(const source of new Set(list)){
   const fn=()=>abortSignal(signal,source.reason);
   abortState.get(source).cleanup.add(fn);
   abortState.get(signal).cleanup.add(()=>abortState.get(source).cleanup.delete(fn))
  }
  return signal
 }
};
globalThis.AbortController=class AbortController{
 #signal=makeSignal();
 get signal(){return this.#signal}
 abort(reason){abortSignal(this.#signal,reason)}
};
// Text/JSON requests use the same origin, cookie and method policy as fetch.
// Async sends start on the next timer turn. The native transfer is synchronous.
globalThis.XMLHttpRequest=class XMLHttpRequest extends Events{
 static UNSENT=0;static OPENED=1;static HEADERS_RECEIVED=2;static LOADING=3;static DONE=4;
 #state=0;#url='';#method='';#async=true;#pending=false;#generation=0;#timer=0;
 #status=0;#body='';#json=null;#headers=new Map();
 setRequestHeader(name,value){
  if(this.readyState!==1||this.#pending)throw new DOMException('Request is not open','InvalidStateError');
  name=String(name).toLowerCase();value=String(value).trim();
  if(!/^[a-z0-9-]+$/.test(name)||/[\r\n\0]/.test(value))throw new DOMException('Invalid header','SyntaxError');
  this.#headers.set(name,this.#headers.has(name)?this.#headers.get(name)+', '+value:value)
 }
 responseType='';
 get readyState(){return this.#state}
 get status(){return this.#status}
 get responseURL(){return this.status?this.#url:''}
 get responseText(){
  if(this.responseType&&this.responseType!=='text')throw new DOMException('Response is not text','InvalidStateError');
  return this.#body
 }
 get response(){if(this.responseType==="arraybuffer")return this.#state===4?this.#body:null;return this.responseType==='json'?this.#json:this.responseText}
 #change(state){this.#state=state;this.dispatchEvent(new Event('readystatechange'))}
 #reset(){
  clearTimeout(this.#timer);this.#generation++;this.#pending=false;
  this.#status=0;this.#body='';this.#json=null
 }
 open(method,url,async=true){
  method=String(method).toUpperCase();
  if(!['GET','POST'].includes(method))throw new DOMException('Unsupported method','NotSupportedError');
  const target=new URL(String(url),document.baseURI);
  this.#reset();this.#headers.clear();this.#method=method;this.#url=target.href;this.#async=Boolean(async);
  this.#change(1)
 }
 send(body=null){
  if(this.readyState!==1||this.#pending)throw new DOMException('Request is not open','InvalidStateError');
  if(!['','text','json','arraybuffer'].includes(this.responseType))throw new DOMException('Unsupported response type','NotSupportedError');
  if(this.#method==='POST'&&blobBytes.has(body)&&body.type&&!this.#headers.has('content-type'))
   this.setRequestHeader('Content-Type',body.type);
  const data=this.#method==='GET'?'':requestBody(body);
  const id=this.#generation;
  this.#pending=true;
  const transfer=()=>{
   if(id!==this.#generation)return;
   const [status=0,text]=(__request(this.#url,this.#method,data,this.withCredentials?'include':'cors',JSON.stringify([...this.#headers]))??[]);
   this.#status=status;
   if(status){
    this.#change(2);if(id!==this.#generation)return;
    this.#body=this.responseType==="arraybuffer"?text.buffer:__responseText(text.buffer);
    this.#change(3);if(id!==this.#generation)return;
    if(this.responseType==='json')try{this.#json=JSON.parse(this.#body)}catch{this.#json=null}
   }
   this.#pending=false;this.#change(4);
   if(id!==this.#generation)return;
   if(!status&&!this.#async)throw new DOMException('Request failed','NetworkError');
   this.dispatchEvent(new Event(status?'load':'error'));
   if(id===this.#generation)this.dispatchEvent(new Event('loadend'))
  };
  if(!this.#async)return transfer();
  this.dispatchEvent(new Event('loadstart'));
  if(id!==this.#generation)return;
  this.#timer=setTimeout(transfer,0);
  if(!this.#timer)queueMicrotask(transfer)
 }
 abort(){
  const pending=this.#pending;
  this.#reset();
  if(pending){
   const id=this.#generation;
   this.#change(4);if(id!==this.#generation)return;
   this.dispatchEvent(new Event('abort'));if(id!==this.#generation)return;
   this.dispatchEvent(new Event('loadend'));if(id!==this.#generation)return
  }
  this.#state=0
 }
};
for(const name of ['UNSENT','OPENED','HEADERS_RECEIVED','LOADING','DONE'])
 Object.defineProperty(XMLHttpRequest.prototype,name,{value:XMLHttpRequest[name]});
globalThis.Window=class extends Events{constructor(){throw TypeError("Illegal constructor")}};
Object.setPrototypeOf(window,Window.prototype);
eventListeners.set(window,Object.create(null));
globalThis.top=globalThis.parent=window;
const winEvents=window;
globalThis.ErrorEvent=class extends Event{};
globalThis.PromiseRejectionEvent=class PromiseRejectionEvent extends Event{
 constructor(type,init){
  if(!(init?.promise instanceof Promise))throw TypeError('Expected Promise');
  super(type,{bubbles:!!init.bubbles,cancelable:!!init.cancelable,composed:!!init.composed});
  this.promise=init.promise;this.reason=init.reason
 }
};
globalThis.__reportRejection=(promise,reason)=>Events.prototype.dispatchEvent.call(window,
 new PromiseRejectionEvent('unhandledrejection',{cancelable:true,promise,reason}));
globalThis.dispatchEvent=e=>{
 const result=Events.prototype.dispatchEvent.call(window,e);
 if(result&&e.type==="error")console.error(e.message||e.error);
 return result
};
globalThis.addEventListener=winEvents.addEventListener.bind(winEvents);
globalThis.removeEventListener=winEvents.removeEventListener.bind(winEvents);
globalThis.Node=class extends Events{
 static ELEMENT_NODE=1;static TEXT_NODE=3;static DOCUMENT_NODE=9;static DOCUMENT_FRAGMENT_NODE=11;
 get parentNode(){return this._parent??null}
 get childNodes(){return this._children}
 get nodeType(){return this.tag==='#text'?3:this.tag==='#document'?9:this.tag==='#fragment'?11:1}
 get ownerDocument(){return this.nodeType===9?null:this._parent?.nodeType===9?this._parent:this._parent?.ownerDocument??this._owner??document}
 cloneNode(deep=false){return cloneInto(this,this.ownerDocument,deep)}
 getRootNode(opts={}){
  let n=this,p;
  while((p=opts.composed?composedParent(n):n._parent))n=p;
  return n
 }
 get isConnected(){return this.getRootNode({composed:true}).nodeType===9}
 get nextSibling(){const a=this._parent?._children;return a?.[a.indexOf(this)+1]??null}
 get previousSibling(){const a=this._parent?._children;return a?.[a.indexOf(this)-1]??null}
 get nodeValue(){return this instanceof CharacterData?this.data:null}
 set nodeValue(v){if(this instanceof CharacterData)this.data=v??''}
 get nodeName(){return this.nodeType===1?this.tagName:this.tag}
 contains(node){for(let n=node;n;n=n._parent)if(n===this)return true;return false}
};
// Documents run in their own Boa realm. Deliver a batch at the next microtask.
const observers=new Set(), registrations=new WeakMap();
globalThis.MutationObserver=class {
 constructor(fn){
  if(typeof fn!=='function')throw new TypeError('Expected observer callback');
  this.callback=fn;this.targets=new Map();this.records=[];this.pending=false
 }
 observe(target,opts={}){
  if(!(target instanceof Node))throw new TypeError('Expected Node');
  const o={...opts};
  o.attributes??=!!(o.attributeFilter||o.attributeOldValue);
  o.characterData??=!!o.characterDataOldValue;
  if(!o.childList&&!o.attributes&&!o.characterData)throw new TypeError('Missing observation type');
  if(!registrations.has(target))registrations.set(target,new Map());
  registrations.get(target).set(this,o);
  this.targets.set(target,o);observers.add(this)
 }
 disconnect(){
  for(const node of this.targets.keys())registrations.get(node).delete(this);
  this.targets.clear();this.records.length=0;observers.delete(this)
 }
 takeRecords(){return this.records.splice(0)}
 enqueue(record){
  if(this.records.length>=1024)return;
  this.records.push(record);
  if(this.pending)return;
  this.pending=true;
  queueMicrotask(()=>{
   this.pending=false;
   const batch=this.takeRecords();
   if(batch.length)this.callback(batch,this)
  })
 }
};
// Parse simple selectors once per query. Stop at the first match for querySelector.
function selectDescendants(root,selector,first){
 const s=String(selector).trim();
 let match;
 if(s==='*')match=()=>true;
 else if(/^[\w-]+$/.test(s)){
  const tag=s.toLowerCase();
  match=n=>n.tag===tag
 }else if(/^#[\w-]+$/.test(s)){
  const id=s.slice(1);
  match=n=>n.attrs.id===id
 }else{
  const paths=s.split(',').map(p=>p.trim().split(/\s+/));
  match=x=>paths.some(a=>{
   let i=a.length-1,p=x;
   if(!p.matches(a[i]))return false;
   while(i>0){p=p._parent?.closest(a[--i]);if(!p)return false}
   return true
  })
 }
 const out=[];
 function walk(n){
  for(const x of n._children){
   if(x.nodeType!==1)continue;
   if(match(x)){
    if(first)return x;
    out.push(x)
   }
   if(x._children.length){
    const found=walk(x);
    if(found)return found
   }
  }
  return null
 }
 const found=walk(root);
 return first?found:out
}
function notifyMutation(target,type,attributeName=null,oldValue=null,addedNodes=[],removedNodes=[]){
 // Visit only registrations on the target and its ancestors. When multiple
 // registrations match, the observer gets one record with the requested old value.
 let interested;
 for(let n=target;n;n=n._parent){
  const list=registrations.get(n);
  if(!list)continue;
  for(const [observer,o] of list){
   if(!o[type]||(n!==target&&!o.subtree))continue;
   if(type==='attributes'&&o.attributeFilter&&!o.attributeFilter.includes(attributeName))continue;
   interested??=new Map();
   const old=type==='attributes'?o.attributeOldValue:o.characterDataOldValue;
   if(old||!interested.has(observer))interested.set(observer,old?oldValue:null)
  }
 }
 if(interested)for(const [observer,value] of interested)
  observer.enqueue({type,target,attributeName,addedNodes,removedNodes,oldValue:value})
}
// Do not dispatch through a page-overridable remove() from removeChild or moves.
// A child-node polyfill may implement remove() by calling parent.removeChild().
function detachNode(node){
 const parent=node._parent;
 if(!parent)return;
 const connected=definitions.size&&node.isConnected;
 invalidateLayout(parent);
 parent._children.splice(parent._children.indexOf(node),1);
 node._parent=null;
 if(connected)customTree(node,false);
 if(observers.size)notifyMutation(parent,'childList',null,null,[],[node])
}
// Expose indexed and named properties without copying the underlying attributes.
const attrMaps=new WeakMap(),tokenLists=new WeakMap();
function liveCollection(cache,node,Type,named=false){
 let list=cache.get(node);
 if(!list){
  const target=new Type(node);
  list=new Proxy(target,{get(obj,key,receiver){
   if(typeof key==='string'){
    if(/^(0|[1-9][0-9]*)$/.test(key))return obj.item(Number(key))??undefined;
    if(named&&!(key in obj))return obj.getNamedItem(key)??undefined
   }
   return Reflect.get(obj,key,receiver)
  }});
  cache.set(node,list)
 }
 return list
}
const attrNamespaces=new WeakMap();
function attributeName(element,namespace,local){
 const ns=String(namespace??''),name=String(local),map=attrNamespaces.get(element);
 if(!ns)return element.hasAttribute(name)&&!map?.has(name)?name:null;
 if(map)for(const [key,a] of map)if(a.namespaceURI===ns&&a.localName===name)return key;
 return null
}
function attributeParts(ns,key){
 const namespaceURI=String(ns??'')||null,name=String(key),parts=name.split(':');
 if(!parts.every(k=>/^[a-zA-Z_\u0080-\uffff][a-zA-Z0-9._\u0080-\uffff-]*$/.test(k))||parts.length>2)
  throw new DOMException('Invalid qualified name','InvalidCharacterError');
 const prefix=parts.length===2?parts[0]:null,localName=parts.at(-1);
 if((prefix&&!namespaceURI)||(prefix==='xml'&&namespaceURI!=='http://www.w3.org/XML/1998/namespace')||
    ((prefix==='xmlns'||name==='xmlns')!==(namespaceURI==='http://www.w3.org/2000/xmlns/')))
  throw new DOMException('Invalid namespace','NamespaceError');
 return {namespaceURI,prefix,localName}
}
globalThis.Attr=class Attr extends Node{
 constructor(owner,name){super();this.ownerElement=owner;this.name=name;this.localName=name;this.namespaceURI=null;this.prefix=null}
 get nodeType(){return 2}
 get nodeName(){return this.name}
 get value(){return this.ownerElement?this.ownerElement.getAttribute(this.name):this.saved}
 set value(v){if(this.ownerElement)this.ownerElement.setAttribute(this.name,v);else this.saved=String(v)}
 get nodeValue(){return this.value}
 set nodeValue(v){this.value=v}
 get textContent(){return this.value}
 set textContent(v){this.value=v}
};
globalThis.NamedNodeMap=class NamedNodeMap{
 constructor(owner){this.owner=owner;this.cache=new Map()}
 get length(){return this.owner.getAttributeNames().length}
 item(i){const name=this.owner.getAttributeNames()[i];return name===undefined?null:this.getNamedItem(name)}
 getNamedItem(name){
  name=String(name);
  if(!this.owner.hasAttribute(name))return null;
  if(!this.cache.has(name)){
   const attr=new Attr(this.owner,name),parts=attrNamespaces.get(this.owner)?.get(name);
   if(parts)Object.assign(attr,parts);
   this.cache.set(name,attr)
  }
  return this.cache.get(name)
 }
 getNamedItemNS(ns,name){
  const key=attributeName(this.owner,ns,name);
  return key===null?null:this.getNamedItem(key)
 }
 removeNamedItemNS(ns,name){
  const a=this.getNamedItemNS(ns,name);
  if(!a)throw new DOMException('Missing attribute','NotFoundError');
  this.owner.removeAttribute(a.name);
  return a
 }
 removeNamedItem(name){
  const attr=this.getNamedItem(name);
  if(!attr)throw new DOMException('Missing attribute','NotFoundError');
  this.owner.removeAttribute(name);return attr
 }
 *[Symbol.iterator](){for(let i=0;i<this.length;i++)yield this.item(i)}
};
function classTokens(raw){
 return [...new Set(raw.split(/[\t\n\f\r ]+/).filter(Boolean))]
}
function validTokens(tokens){
 return tokens.map(t=>{
  t=String(t);
  if(!t||/[\t\n\f\r ]/.test(t))throw new DOMException('Invalid token',t?'InvalidCharacterError':'SyntaxError');
  return t
 })
}
globalThis.DOMTokenList=class DOMTokenList{
 constructor(owner){this.owner=owner}
 get value(){return this.owner.getAttribute('class')??''}
 set value(v){this.owner.setAttribute('class',String(v))}
 get length(){return classTokens(this.value).length}
 item(i){return classTokens(this.value)[i]??null}
 contains(k){return classTokens(this.value).includes(String(k))}
 add(...tokens){this.value=[...new Set([...this,...validTokens(tokens)])].join(' ')}
 remove(...tokens){const drop=new Set(validTokens(tokens));this.value=[...this].filter(t=>!drop.has(t)).join(' ')}
 toggle(token,force){
  const [key]=validTokens([token]),had=this.contains(key);
  const next=force===undefined?!had:Boolean(force);
  if(had!==next){if(next)this.add(key);else this.remove(key)}
  return next
 }
 replace(old,next){
  [old,next]=validTokens([old,next]);
  if(!this.contains(old))return false;
  this.value=[...new Set([...this].map(t=>t===old?next:t))].join(' ');return true
 }
 *values(){for(let i=0;;i++){const token=this.item(i);if(token===null)return;yield token}}
 *keys(){for(let i=0;i<this.length;i++)yield i}
 *entries(){let i=0;for(const value of this)yield [i++,value]}
 [Symbol.iterator](){return this.values()}
 forEach(fn,ctx){for(const [i,t] of this.entries())fn.call(ctx,t,i,this)}
 toString(){return this.value}
};
class Element extends Node{
 attachShadow(options){
  const mode=options?.mode;
  if(mode!=='open'&&mode!=='closed')throw TypeError('Expected open or closed');
  if(!(this instanceof NativeHTML)||shadowTrees.has(this)||!(permittedHosts.has(this.tag)||validElementName(this.tag)))
   throw new DOMException('Invalid shadow host','NotSupportedError');
  const root=new ShadowRoot(shadowKey,this,mode);shadowTrees.set(this,root);return root
 }
 get shadowRoot(){const root=shadowTrees.get(this);return root?.mode==='open'?root:null}
 get assignedSlot(){const slot=assignedSlotFor(this);return slot?.getRootNode().mode==='open'?slot:null}
 get slot(){return this.getAttribute('slot')??''}
 set slot(v){this.setAttribute('slot',v)}
 getAttributeNodeNS(ns,name){return this.attributes.getNamedItemNS(ns,name)}
 getAttributeNS(ns,name){const k=attributeName(this,ns,name);return k===null?null:this.getAttribute(k)}
 hasAttributeNS(ns,name){return attributeName(this,ns,name)!==null}
 removeAttributeNS(ns,name){const k=attributeName(this,ns,name);if(k!==null)this.removeAttribute(k)}
 setAttributeNS(ns,key,value){
  key=String(key);
  const parts=attributeParts(ns,key);
  const current=attributeName(this,ns,parts.localName);
  if(current!==null){this.setAttribute(current,value);return}
  if(!attrNamespaces.has(this))attrNamespaces.set(this,new Map());
  attrNamespaces.get(this).set(key,parts);
  this.setAttribute(key,value)
 }
 getAttributeNames(){return Object.keys(this.attrs)}
 get namespaceURI(){return this instanceof NativeSVG?'http://www.w3.org/2000/svg':this instanceof NativeHTML?'http://www.w3.org/1999/xhtml':null}
 get attributes(){return liveCollection(attrMaps,this,NamedNodeMap,true)}
 getAttributeNode(name){return this.attributes.getNamedItem(name)}
 constructor(tag,attrs={}){
  super();
  if(tag.includes('-')&&!definitions.has(tag))upgradeCandidates.add(tag);
  this.uid=nodes.push(this)-1;this.tagName=tag.toUpperCase();this.tag=tag;this.attrs=Object.assign(Object.create(null),attrs);
  this._children=[];this._parent=null;
  if(['input','textarea','button','option','select','output','progress','meter','li','data'].includes(tag))this.value=attrs.value||'';
  this.dataset=Object.create(null);
  for(let k in attrs)if(k.startsWith('data-'))this.dataset[k.slice(5)]=attrs[k];
  this.scrollTop=0
 }
 get style(){return inlineStyle(this)}
 set style(v){inlineStyle(this).cssText=v}
 getBoundingClientRect(){
  if(this===document.documentElement)return new DOMRect(0,0,innerWidth,innerHeight);
  return new DOMRect(...(measure(this)?.rect??[]))
 }
 get clientHeight(){return this.getBoundingClientRect().height}
 get clientWidth(){return this.getBoundingClientRect().width}
 get offsetWidth(){return this.getBoundingClientRect().width}
 get offsetHeight(){return this.getBoundingClientRect().height}
 getClientRects(){
  return measure(this)||this===document.documentElement?[this.getBoundingClientRect()]:[]
 }
 // Native accessors must work even when a polyfill overrides childNodes.
 get children(){return this._children.filter(x=>x.nodeType===1)}
 get firstChild(){return this._children[0]||null}
 get parentElement(){return this._parent?.nodeType===1?this._parent:null}
 get firstElementChild(){return this.children[0]??null}
 get lastChild(){return this._children.at(-1)??null}
 get lastElementChild(){return this.children.at(-1)??null}
 get localName(){return this.nodeType===1?this.tag:null}
 getElementsByTagName(tag){
  const wanted=String(tag).toLowerCase(),out=[];
  function walk(parent){
   for(const node of parent._children){
    if(node.nodeType!==1)continue;
    if(wanted==='*'||node.tag===wanted)out.push(node);
    if(node._children.length)walk(node)
   }
  }
  walk(this);return out
 }
 getElementsByClassName(names){const list=String(names).trim().split(/\s+/);return this.querySelectorAll('*').filter(n=>list.every(k=>n.classList.contains(k)))}
 get textContent(){return this instanceof CharacterData?this.data:this._children.filter(x=>x.nodeType!==7&&x.nodeType!==8).map(x=>x.textContent).join('')}
 set textContent(v){
  if(this instanceof CharacterData){this.data=String(v??'');return}
  if(v==null||v==='')this.replaceChildren();else this.replaceChildren(String(v))
 }
 get classList(){return liveCollection(tokenLists,this,DOMTokenList)}
 set classList(v){this.classList.value=v}
 setAttribute(k,v){
  invalidateLayout(this);
  const old=this.getAttribute(k);this.attrs[k]=String(v);
  if(k==="src"){enqueueScript(this);if(this instanceof MediaElement)attachMedia(this)}
  reaction(this,'attributeChangedCallback',k,old,this.getAttribute(k),null);
  if(observers.size)notifyMutation(this,'attributes',k,old)
 }
 getAttribute(k){return this.attrs[k]??null}
 hasAttributes(){return this.getAttributeNames().length>0}
 hasAttribute(k){return k in this.attrs}
 removeAttribute(k){
  if(!this.hasAttribute(k))return;
  const old=this.attrs[k],cache=attrMaps.get(this)?.cache,attr=cache?.get(k);
  if(attr){attr.saved=old;attr.ownerElement=null;cache.delete(k)}
  invalidateLayout(this);
  attrNamespaces.get(this)?.delete(k);
  delete this.attrs[k];
  if(k==='src'&&this instanceof MediaElement)attachMedia(this);
  reaction(this,'attributeChangedCallback',k,old,this.getAttribute(k),null);
  if(observers.size)notifyMutation(this,'attributes',k,old)
 }
 remove(){detachNode(this)}
 replaceChild(node,old){
  if(!(node instanceof Node)||!(old instanceof Node))throw new TypeError('Expected Node');
  if(old._parent!==this)throw new DOMException('Node is not a child','NotFoundError');
  if(node===old)return old;
  if(node.contains(this)||node.nodeType===9||node.nodeType===2||![1,9,11].includes(this.nodeType))
   throw new DOMException('Invalid child','HierarchyRequestError');
  this.insertBefore(node,old);
  if(old._parent===this)detachNode(old);
  return old
 }
 removeChild(x){
  if(x._parent!==this)throw new DOMException('Node is not a child','NotFoundError');
  detachNode(x);return x
 }
 insertBefore(x,ref){
  if(ref==null)return this.appendChild(x);
  if(ref._parent!==this)throw Error('NotFoundError');
  if(x===ref)return x;
  validateInsertion(this,x);
  if(x.tag==='#fragment'){
   for(const child of [...x._children])this.insertBefore(child,ref)
  }else{
   invalidateLayout(this);
   detachNode(x);x._parent=this;this._children.splice(this._children.indexOf(ref),0,x);
   enqueueScript(x);
   if(definitions.size&&this.isConnected)customTree(x,true);
   if(observers.size)notifyMutation(this,'childList',null,null,[x])
  }
  return x
 }
 appendChild(x){this.append(x);return x}
 append(...xs){for(let x of xs){
  if(!(x instanceof Node))x=new Text(x);
  validateInsertion(this,x);
  if(x.tag==='#fragment'){this.append(...x._children);continue}
  invalidateLayout(this);
  detachNode(x);x._parent=this;this._children.push(x);
  enqueueScript(x);
  if(definitions.size&&this.isConnected)customTree(x,true);
  if(observers.size)notifyMutation(this,'childList',null,null,[x])
 }}
 prepend(...xs){this.replaceChildren(...xs,...this._children)}
 replaceChildren(...xs){
  invalidateLayout(this);
  const removed=this._children.splice(0);
  for(let n of removed)n._parent=null;
  if(definitions.size&&this.isConnected)for(const n of removed)customTree(n,false);
  if(removed.length&&observers.size)notifyMutation(this,'childList',null,null,[],removed);
  this.append(...xs)
 }
 matches(s){
  if(!s||this.tag.startsWith('#'))return false;
  let tag=s.match(/^[\w-]+/);if(tag&&tag[0]!==this.tag)return false;
  for(const m of s.matchAll(/([.#])([\w-]+)|\[([\w-]+)(?:=["']?([^"'\]]*)["']?)?\]/g)){
   if(m[1]==='#'?this.id!==m[2]:m[1]==='.'?!this.classList.contains(m[2]):!this.hasAttribute(m[3])||(m[4]!=null&&this.attrs[m[3]]!==m[4]))return false
  }
  return !s.includes(':')
 }
 closest(s){for(let p=this;p;p=p._parent)if(p.matches(s))return p;return null}
 querySelectorAll(s){return selectDescendants(this,s,false)}
 querySelector(s){return selectDescendants(this,s,true)}
 get scrollHeight(){return this.childNodes.length}
 focus(){
  if(!this.isConnected||this.disabled||document.activeElement===this)return;
  const old=document.activeElement;
  old?.blur();
  document.activeElement=this;
  this.dispatchEvent(new FocusEvent('focus',{relatedTarget:old}));
  this.dispatchEvent(new FocusEvent('focusin',{bubbles:true,relatedTarget:old}))
 }
 blur(){
  if(document.activeElement!==this)return;
  document.activeElement=null;
  this.dispatchEvent(new FocusEvent('blur'));
  this.dispatchEvent(new FocusEvent('focusout',{bubbles:true}))
 }
 scrollTo(pos,y){
  this.scrollTop=Number(typeof pos==='object'?pos.top:y)||0;
  this.followEnd=this.scrollTop>0&&this.scrollTop>=this.scrollHeight;
 }
 scrollIntoView(){if(this.parentNode)this.parentNode.followEnd=true}
 click(){if(!this.disabled&&this.dispatchEvent(new Event('click',{bubbles:true,composed:true}))&&this.tag==='button'&&!['button','reset'].includes(this.type))this.closest('form')?.requestSubmit(this)}
}
for(let [key,k] of Object.entries({id:'id',href:'href',className:'class',src:'src',type:'type'}))
 Object.defineProperty(Element.prototype,key,{get(){return this.attrs[k]||''},set(v){this.setAttribute(k,v)}});
for(let k of ['hidden','disabled','checked'])Object.defineProperty(Element.prototype,k,{get(){return this.hasAttribute(k)},set(v){if(v)this.setAttribute(k,'');else this.removeAttribute(k)}});
// Autonomous custom elements. During upgrade super() returns the existing DOM node.
const definitions=new Map(), constructors=new Map(), pendingNames=new Map();
// A definition with no previously created candidates needs no document walk.
// Detached nodes are upgraded on insertion. Existing nodes retain tree order.
const upgradeCandidates=new Set(),shadowWarnings=new Set();
function traceOwnProperties(node,def){
 if(shadowWarnings.has(def))return;
 shadowWarnings.add(def);
 for(let proto=def.ctor.prototype;proto&&proto!==NativeHTML.prototype;proto=Object.getPrototypeOf(proto)){
  for(const key of Object.keys(node)){
   if(Object.hasOwn(proto,key))console.warn('DOM own property shadows component',node.tag,key)
  }
 }
}
const customState=new WeakMap(), upgradeStack=[];
function reaction(node,key,...args){
 const def=customState.get(node);
 if(!def||def.failed||!def.ready)return;
 if(key==='attributeChangedCallback'&&!def.observed.has(args[0]))return;
 try{def.ctor.prototype[key]?.apply(node,args)}catch(e){callbackError(3,e)}
}
function upgradeElement(node){
 const def=definitions.get(node.tag);
 if(!def||customState.has(node)||!(node instanceof NativeHTML))return;
 customState.set(node,{ready:false});
 const frame={node,ctor:def.ctor,used:false};
 upgradeStack.push(frame);
 try{
  Object.setPrototypeOf(node,def.ctor.prototype);
  if(__traceJS)traceOwnProperties(node,def);
  if(new def.ctor()!==node||!frame.used)throw TypeError('Invalid custom element constructor');
  customState.set(node,def)
 }catch(e){customState.set(node,{failed:true});callbackError(3,e);return}
 finally{upgradeStack.pop()}
 for(const k of node.getAttributeNames())reaction(node,'attributeChangedCallback',k,null,node.getAttribute(k),null)
}
// Snapshot in tree order before constructors or callbacks mutate the subtree.
function subtree(root){
 const pending=[root],list=[];
 while(pending.length){
  const node=pending.pop();list.push(node);
  const children=node._children;
  for(let i=children.length-1;i>=0;i--)pending.push(children[i]);
  if(shadowTrees.has(node))pending.push(shadowTrees.get(node))
 }
 return list
}
function customTree(root,connected){
 if(!definitions.size)return;
 for(const node of subtree(root)){
  if(connected)upgradeElement(node);
  reaction(node,connected?'connectedCallback':'disconnectedCallback')
 }
}
globalThis.HTMLElement=class extends Element{
 get innerText(){
  if(!this.isConnected||this.hidden)return this.textContent;
  const parts=[];
  const visit=node=>{
   if(node.nodeType===3){parts.push(node.data);return}
   if(node.nodeType!==1||node.hidden||['script','style','template'].includes(node.tag))return;
   if(node.tag==='br'){parts.push('\n');return}
   for(const child of node._children)visit(child)
  };
  visit(this);return parts.join('')
 }
 set innerText(value){
  const fragment=document.createDocumentFragment();
  for(const [index,line] of String(value).split(/\r\n?|\n/).entries()){
   if(index)fragment.appendChild(document.createElement('br'));
   if(line)fragment.appendChild(document.createTextNode(line))
  }
  this.replaceChildren(fragment)
 }
 constructor(tag,attrs,text){
  const frame=upgradeStack.at(-1);
  if(frame&&frame.ctor===new.target&&!frame.used){frame.used=true;return frame.node}
  const name=constructors.get(new.target);
  super(name??tag,attrs,text);
  if(name){
   const def=definitions.get(name);
   customState.set(this,def);
   if(__traceJS)traceOwnProperties(this,def)
  }
 }
};
function validElementName(name){
 return /^[a-z][a-z0-9._-]*-[a-z0-9._-]*$/.test(name)&&!['annotation-xml','color-profile','font-face','font-face-src','font-face-uri','font-face-format','font-face-name','missing-glyph'].includes(name)
}
globalThis.CustomElementRegistry=class {constructor(){throw TypeError("Illegal constructor")}};
globalThis.customElements=Object.create(CustomElementRegistry.prototype);
Object.assign(CustomElementRegistry.prototype,{
 define(name,ctor,options){
  name=String(name);
  if(!validElementName(name))throw SyntaxError('Invalid custom element name');
  if(options?.extends||definitions.has(name)||constructors.has(ctor))throw new DOMException('Operation not supported','NotSupportedError');
  if(typeof ctor!=='function'||!(ctor.prototype instanceof NativeHTML))throw TypeError('Expected HTMLElement subclass');
  const observed=new Set(ctor.prototype.attributeChangedCallback?Array.from(ctor.observedAttributes??[],String):[]);
  definitions.set(name,{ctor,observed,ready:true});constructors.set(ctor,name);
  if(upgradeCandidates.delete(name))for(const node of subtree(document)){
   if(node.tag!==name)continue;
   if(customState.has(node))continue;
   upgradeElement(node);
   if(node.isConnected)reaction(node,'connectedCallback')
  }
  pendingNames.get(name)?.resolve(ctor);pendingNames.delete(name)
 },
 get(name){return definitions.get(String(name))?.ctor},
 getName(ctor){return constructors.get(ctor)??null},
 whenDefined(name){
  name=String(name);
  if(!validElementName(name))return Promise.reject(SyntaxError('Invalid custom element name'));
  if(definitions.has(name))return Promise.resolve(this.get(name));
  if(!pendingNames.has(name)){
   let resolve;const promise=new Promise(r=>resolve=r);
   pendingNames.set(name,{promise,resolve})
  }
  return pendingNames.get(name).promise
 },
 upgrade(root){for(const node of subtree(root))upgradeElement(node)}
});

globalThis.SVGElement=class extends Element{};
const NativeHTML=HTMLElement, NativeSVG=SVGElement;
const initialScripts=[],externalQueue=[],startedScripts=new WeakSet();
let externalScript=null;
function enqueueScript(node){
 if(node.tag!=='script'||startedScripts.has(node)||!node.isConnected||!node.attrs.src)return;
 if(!['','text/javascript','application/javascript','text/ecmascript','application/ecmascript','application/x-javascript'].includes((node.type||'').trim().toLowerCase()))return;
 startedScripts.add(node);
 if(node.attrs.integrity||node.integrity){
  queueMicrotask(()=>node.dispatchEvent(new Event('error')));return
 }
 externalQueue.push([node,node.src,node.crossOrigin])
}
function takeExternalScript(){
 if(!externalQueue.length)return '';
 const [node,url,crossOrigin]=externalQueue.shift();
 externalScript=node;return JSON.stringify([url,crossOrigin])
}
globalThis.HTMLScriptElement=class extends NativeHTML{
 constructor(attrs){super('script',attrs)}
 get crossOrigin(){return this.getAttribute('crossorigin')}
 set crossOrigin(v){if(v==null)this.removeAttribute('crossorigin');else this.setAttribute('crossorigin',v)}
 get type(){return this.getAttribute('type')??''}
 set type(v){this.setAttribute('type',v)}
 get text(){return this.textContent}
 set text(v){this.textContent=v}
 get src(){return this.hasAttribute('src')?__absoluteURL(this.attrs.src):''}
 set src(value){this.setAttribute('src',value)}
};
// Built-in HTML interfaces share the same construction path in the parser,
// document factories, fragments and cloneNode.
const htmlTypes=new Map();
function htmlType(tag,name,strings=[],booleans=[],parent=NativeHTML){
 const ctor=class extends parent{};
 Object.defineProperty(ctor,'name',{value:name});
 globalThis[name]=ctor;
 htmlTypes.set(tag,ctor);
 for(const key of strings){
  const attr=key.toLowerCase();
  Object.defineProperty(ctor.prototype,key,{configurable:true,enumerable:true,
   get(){
    const raw=this.getAttribute(attr);
    if(raw===null)return '';
    return ['src','href','action','poster'].includes(attr)?__absoluteURL(raw):raw
   },
   set(v){this.setAttribute(attr,v)}
  })
 }
 for(const key of booleans){
  const attr=key.toLowerCase();
  Object.defineProperty(ctor.prototype,key,{configurable:true,enumerable:true,
   get(){return this.hasAttribute(attr)},
   set(v){if(v)this.setAttribute(attr,'');else this.removeAttribute(attr)}
  })
 }
 return ctor
}
htmlType('img','HTMLImageElement',['src','alt','srcset','sizes','loading','decoding','useMap'],['isMap']);
// Reflect URL components from the current attribute, including relative hrefs.
// Attribute changes and component setters share the URL parser used by URL.
function hyperlink(tag,name){
 const type=htmlType(tag,name,['target','rel','download','hreflang']);
 function parse(node){
  const href=node.getAttribute('href');
  return href===null?null:JSON.parse(__url(href,'base',node.ownerDocument.baseURI))
 }
 for(const key of ['href','origin','protocol','username','password','host','hostname','port','pathname','search','hash']){
  Object.defineProperty(type.prototype,key,{
   configurable:true,enumerable:true,
   get(){
    const url=parse(this);
    if(url)return url[key];
    return key==='href'?(this.getAttribute('href')??''):key==='protocol'?':':''
   },
   set:key==='origin'?undefined:function(v){
    if(key==='href'){this.setAttribute('href',String(v));return}
    const url=parse(this);
    if(url)this.setAttribute('href',JSON.parse(__url(url.href,key,String(v))).href)
   }
  })
 }
 type.prototype.toString=function(){return this.href}
}
hyperlink('a','HTMLAnchorElement');
hyperlink('area','HTMLAreaElement');
htmlType('input','HTMLInputElement',['name','placeholder','accept','autocomplete'],['readOnly','required','multiple']);
htmlType('textarea','HTMLTextAreaElement',['name','placeholder'],['readOnly','required']);
htmlType('button','HTMLButtonElement',['name','formAction']);
htmlType('form','HTMLFormElement',['name','action','method','target'],['noValidate']);
htmlType('select','HTMLSelectElement',['name'],['multiple','required']);
htmlType('option','HTMLOptionElement',['label'],['selected']);
htmlType('div','HTMLDivElement',['align']);
htmlType('span','HTMLSpanElement');
htmlType('iframe','HTMLIFrameElement',['src','srcdoc','name','allow','loading'],['allowFullscreen']);
htmlType('canvas','HTMLCanvasElement');
const MediaElement=htmlType('audio','HTMLMediaElement',['src','preload'],['autoplay','loop','controls']);
htmlType('audio','HTMLAudioElement',[],[],MediaElement);
htmlType('video','HTMLVideoElement',['poster'],['playsInline'],MediaElement);
htmlType('source','HTMLSourceElement',['src','srcset','media','sizes']);
htmlType('link','HTMLLinkElement',['href','rel','media','as']);
htmlType('style','HTMLStyleElement',['media']);
htmlType('label','HTMLLabelElement');
Object.defineProperty(HTMLLabelElement.prototype,'htmlFor',{
 get(){return this.getAttribute('for')??''},set(v){this.setAttribute('for',v)}
});
Object.defineProperty(HTMLFormElement.prototype,'elements',{
 get(){return this.querySelectorAll('input,button,select,textarea,fieldset,output')}
});
let formNavigation=null;
function submitForm(form,submitter){
 if(!form.isConnected||!['','get'].includes(form.method.toLowerCase()))return;
 if(form.target&&!['_self','_top','_parent'].includes(form.target.toLowerCase()))return;
 const url=new URL(form.getAttribute('action')||document.URL,document.baseURI);
 const params=new URLSearchParams();
 for(const field of form.elements){
  const name=field.getAttribute('name'),type=field.type?.toLowerCase();
  if(!name||field.disabled||!['button','input','textarea','select'].includes(field.tag))continue;
  if((field.tag==='button'||['submit','reset','button','file','image'].includes(type))&&field!==submitter)continue;
  if(['radio','checkbox'].includes(type)&&!field.checked)continue;
  if(field.tag==='select'){
   const options=field.querySelectorAll('option').filter(o=>!o.disabled);
   let selected=options.filter(o=>o.selected);
   if(!field.multiple&&!selected.length)selected=options.slice(0,1);
   for(const option of selected)params.append(name,option.getAttribute('value')??option.textContent)
  }else params.append(name,['radio','checkbox'].includes(type)&&!field.hasAttribute('value')?'on':field.value)
 }
 url.search=params.toString();
 formNavigation=url.href
}
HTMLFormElement.prototype.submit=function(){submitForm(this,null)};
HTMLFormElement.prototype.requestSubmit=function(submitter=null){
 if(this.dispatchEvent(new Event('submit',{bubbles:true,cancelable:true,submitter})))submitForm(this,submitter)
};
function enterField(field){
 field.focus();
 const opts={key:'Enter',code:'Enter',keyCode:13,which:13,bubbles:true,cancelable:true,composed:true};
 if(field.dispatchEvent(new KeyboardEvent('keydown',opts))&&field.dispatchEvent(new KeyboardEvent('keypress',opts))){
  const form=field.closest('form');
  if(form){
   const button=form.elements.find(n=>n.tag==='button'&&!['button','reset'].includes(n.type)||n.tag==='input'&&n.type==='submit');
   if(button)button.click();
   else if(form.elements.filter(n=>n.tag==='input'&&['','text','search','email','url','password','number','tel'].includes(n.type)).length<=1)form.requestSubmit()
  }
 }
 field.dispatchEvent(new KeyboardEvent('keyup',opts))
}
function makeHTML(tag,attrs,text){
 if(tag==='template')return new HTMLTemplateElement(attrs);
 if(tag==='script')return new HTMLScriptElement(attrs);
 const Type=htmlTypes.get(tag)??NativeHTML;
 return new Type(tag,attrs,text)
}
globalThis.Image=function Image(width,height){
 if(!new.target)throw TypeError('Image requires new');
 const img=makeHTML('img');
 if(width!==undefined)img.width=Number(width)>>>0;
 if(height!==undefined)img.height=Number(height)>>>0;
 return img
};
Image.prototype=HTMLImageElement.prototype;
function makeNode(parent,tag,attrs,text){
 if(tag==='script'){const node=new HTMLScriptElement(attrs);startedScripts.add(node);return node}
 if(tag==='#text')return new Text(text);
 if(tag==='#comment')return new Comment(text);
 if(tag==='svg'||(parent instanceof NativeSVG&&parent.tag!=='foreignObject'))return new NativeSVG(tag,attrs,text);
 return makeHTML(tag,attrs,text)
}
globalThis.CharacterData=class extends Element{
 constructor(tag,attrs,text){
  super(tag,attrs);
  this._data=String(text)
 }
 get data(){return this._data}
 set data(v){
  invalidateLayout(this);
  const old=this._data;this._data=String(v);
  if(old!==undefined&&observers.size)notifyMutation(this,'characterData',null,old)
 }
 get length(){return this.data.length}
 appendData(text){this.data+=String(text)}
 substringData(start,count){return this.data.slice(start,start+count)}
};
globalThis.Text=class extends CharacterData{
 constructor(text=''){super('#text',{},String(text))}
};
globalThis.Comment=class extends CharacterData{
 constructor(data=''){super('#comment',{},String(data))}
 get nodeType(){return 8}
};
globalThis.CDATASection=class extends Text{
 get nodeType(){return 4}
 get nodeName(){return '#cdata-section'}
};
globalThis.ProcessingInstruction=class extends CharacterData{
 constructor(target,data){super('#pi',{},String(data));this.target=target}
 get nodeType(){return 7}
 get nodeName(){return this.target}
};
globalThis.DocumentFragment=class extends Element{constructor(){super('#fragment')}};
// A shadow tree has its own selector scope. Host links are followed only by
// shadow-including operations, never by ordinary parent/child traversal.
const shadowTrees=new WeakMap(), shadowHosts=new WeakMap();
function composedParent(node){return node._parent??shadowHosts.get(node)??null}
function validateInsertion(parent,node){
 if(shadowHosts.has(node)||node.nodeType===2||node.nodeType===9)throw new DOMException('Invalid child','HierarchyRequestError');
 for(let p=parent;p;p=composedParent(p)){
  if(p===node)throw new DOMException('DOM cycle','HierarchyRequestError')
 }
}
const shadowKey={};
globalThis.ShadowRoot=class ShadowRoot extends DocumentFragment{
 constructor(key,host,mode){
  if(key!==shadowKey)throw TypeError('Illegal constructor');
  super();shadowHosts.set(this,host);this._owner=host.ownerDocument;
  Object.defineProperty(this,'mode',{value:mode})
 }
 get host(){return shadowHosts.get(this)}
};
const permittedHosts=new Set('article aside blockquote body div footer h1 h2 h3 h4 h5 h6 header main nav p section span'.split(' '));
function assignedSlotFor(node){
 const root=shadowTrees.get(node.parentNode);
 if(!root||![1,3].includes(node.nodeType))return null;
 const name=node.getAttribute('slot')??'';
 return root.getElementsByTagName('slot').find(slot=>slot.name===name)??null
}
const Slot=htmlType('slot','HTMLSlotElement',['name']);
Object.assign(Slot.prototype,{
 assignedNodes(options={}){
  const host=shadowHosts.get(this.getRootNode());
  if(!host)return [];
  const nodes=host.childNodes.filter(node=>assignedSlotFor(node)===this);
  if(!options.flatten)return nodes;
  const source=nodes.length?nodes:this.childNodes.filter(n=>[1,3].includes(n.nodeType));
  return source.flatMap(n=>n instanceof Slot&&shadowHosts.has(n.getRootNode())?n.assignedNodes(options):[n])
 },
 assignedElements(options){return this.assignedNodes(options).filter(n=>n.nodeType===1)}
});
globalThis.HTMLTemplateElement=class extends NativeHTML{
 constructor(attrs={}){
  super('template',attrs);this.content=new DocumentFragment();
  this.content._owner=templateDocument
 }
 get innerHTML(){return this.content.innerHTML}
 set innerHTML(html){this.content.innerHTML=html}
};
// Copy DOM state only. Listeners, JS properties and tree links belong to the original.
// Upgrade only after copying the entire tree. A template's inert document
// has no registry. Import into the active document runs constructors even
// when the returned fragment has not been connected yet.
function cloneInto(node,owner,deep){
 if(shadowHosts.has(node))throw new DOMException('Cannot clone shadow root','NotSupportedError');
 const copy=copyNode(node,owner,deep);
 if(owner===document&&definitions.size){
  for(const candidate of subtree(copy))upgradeElement(candidate)
 }
 return copy
}
function copyNode(node,owner,deep){
 let copy;
 switch(node.nodeType){
  case 3:copy=new Text(node.data);break;
  case 4:copy=new CDATASection(node.data);break;
  case 7:copy=new ProcessingInstruction(node.target,node.data);break;
  case 8:copy=new Comment(node.data);break;
  case 9:copy=owner=new Document();break;
  case 11:copy=new DocumentFragment();break;
  default:{
   const attrs={...node.attrs};
   if(node instanceof NativeSVG)copy=new NativeSVG(node.tag,attrs);
   else if(node.tag==='template')copy=new HTMLTemplateElement(attrs);
   else if(node.tag==='script'){
    copy=new HTMLScriptElement(attrs);
    if(startedScripts.has(node))startedScripts.add(copy)
   }else copy=makeHTML(node.tag,attrs);

   if(node.tag==='textarea'||node.tag==='input')copy.value=node.value
  }
 }
 copy._owner=owner;
 if(deep){
  for(const child of node._children)copy.appendChild(copyNode(child,owner,true));
  if(node instanceof HTMLTemplateElement){
   for(const child of node.content._children)copy.content.appendChild(copyNode(child,copy.content.ownerDocument,true))
  }
 }
 return copy
}
const allCollections=new WeakMap(),allOwners=new WeakMap();
globalThis.HTMLAllCollection=class {
 constructor(){throw TypeError('Illegal constructor')}
 get length(){return allOwners.get(this).getElementsByTagName('*').length}
 item(key){
  if(key==null)return null;
  if(!/^(0|[1-9]\d*)$/.test(String(key)))return this.namedItem(key);
  return allOwners.get(this).getElementsByTagName('*')[Number(key)]??null
 }
 namedItem(key){
  key=String(key);
  if(!key)return null;
  const found=allOwners.get(this).getElementsByTagName('*').filter(n=>n.id===key||
   (['embed','form','iframe','img','object','a','area','input','select','textarea','button'].includes(n.tag)&&n.getAttribute('name')===key));
  return found.length>1?found:found[0]??null
 }
 *[Symbol.iterator](){yield* allOwners.get(this).getElementsByTagName('*')}
};
globalThis.Document=class extends Element{
 importNode(node,deep=false){
  if(!(node instanceof Node))throw TypeError('Expected Node');
  if(node.nodeType===9)throw new DOMException('Operation not supported','NotSupportedError');
  return cloneInto(node,this,deep)
 }
 get all(){
  if(!allCollections.has(this)){
   const list=Object.setPrototypeOf(__newHTMLAll(),HTMLAllCollection.prototype);
   allOwners.set(list,this);allCollections.set(this,list)
  }
  return allCollections.get(this)
 }
 get implementation(){return domImplementation}
 constructor(){super('#document')}
 createElement(t){
  const tag=String(t).toLowerCase();
  const node=makeHTML(tag);
  node._owner=this;
  if(this===document)upgradeElement(node);
  return node
 }
 createElementNS(ns,t){return ns==='http://www.w3.org/2000/svg'?new NativeSVG(t):ns==='http://www.w3.org/1999/xhtml'?this.createElement(t):new Element(t)}
 createComment(s){return new Comment(s)}
 createProcessingInstruction(target,data){
  if(!/^[a-zA-Z_:][a-zA-Z0-9._:-]*$/.test(target)||String(data).includes('?>'))throw Error('InvalidCharacterError');
  return new ProcessingInstruction(target,data)
 }
 createTextNode(s){return new Text(s)}
 createDocumentFragment(){return new DocumentFragment()}
 get scripts(){return this.getElementsByTagName('script')}
 getElementById(id){
  const key=String(id);
  function find(parent){
   for(const node of parent.childNodes){
    if(node.attrs.id===key)return node;
    if(node.childNodes.length){const match=find(node);if(match)return match}
   }
   return null
  }
  return key?find(this):null
 }
};
// Expose DOM methods on the prototypes used by libraries that capture native methods.
for(const key of ['firstChild','lastChild','parentElement','textContent','appendChild','insertBefore','removeChild','replaceChild']){
 Object.defineProperty(Node.prototype,key,Object.getOwnPropertyDescriptor(Element.prototype,key));
 delete Element.prototype[key]
}
for(const proto of [Document.prototype,DocumentFragment.prototype]){
 for(const key of ['append','prepend','replaceChildren','children','firstElementChild','lastElementChild','querySelector','querySelectorAll'])
  Object.defineProperty(proto,key,Object.getOwnPropertyDescriptor(Element.prototype,key))
}
DocumentFragment.prototype.getElementById=Document.prototype.getElementById;
const domImplementation={
 createHTMLDocument(title){
  const doc=new Document();
  doc.URL=doc.baseURI='about:blank';doc.defaultView=doc.location=null;
  doc.documentElement=doc.createElement('html');
  doc.head=doc.createElement('head');doc.body=doc.createElement('body');
  doc.append(doc.documentElement);doc.documentElement.append(doc.head,doc.body);
  doc.title=arguments.length?String(title):'';
  if(arguments.length){
   const el=doc.createElement('title');el.textContent=doc.title;doc.head.append(el)
  }
  doc.readyState='complete';return doc
 }
};
const document=globalThis.document=new Document();
const templateDocument=new Document();
templateDocument.defaultView=null;
templateDocument.URL=templateDocument.baseURI='about:blank';
Object.defineProperty(document,'cookie',{
 get(){return __cookie()},set(v){__cookie(String(v))}
});
function appendRows(root,tree){
 // Node IDs also include internally created fragments and custom-element children.
 // Input row offsets refer only to nodes emitted by the HTML parser.
 const indexed=[root];
 for(const [p,tag,attrs,text] of tree){
  const parent=indexed[p],node=makeNode(parent,tag,attrs,text);
  parent.append(node);
  indexed.push(node instanceof HTMLTemplateElement?node.content:node)
 }
}
function init(tree,loc){
 globalThis.location=document.location=loc;
 document.defaultView=window;document.URL=document.baseURI=loc.href;
 document.readyState='loading';
 appendRows(document,tree);
 initialScripts.push(...document.scripts);document.currentScript=null;
 document.head=document.querySelector('head');
 document.body=document.querySelector('body');document.documentElement=document.querySelector('html');
 document.title=document.querySelector('title')?.textContent||'';
 for(let f of document.querySelectorAll('form'))for(let n of f.querySelectorAll('[name]'))if(!(n.attrs.name in f))f[n.attrs.name]=n;
}
function action(id,fields){
 formNavigation=null;
 for(const [k,v] of Object.entries(fields)){
  let n=nodes[k];if(n&&n.value!==v){n.value=v;n.dispatchEvent(new Event('input',{bubbles:true}))}
 }
 const node=nodes[id];
 if(node?.tag==='input')enterField(node);else node?.click()
}
function paintRows(measuring=false){
 let out=[];
 function walk(n,parent){
  if(n.tag==='#text'){out.push([parent,n.tag,{},n.data]);return}
  if(n.nodeType===7||n.nodeType===8)return;
  if(['style','script','head','template','noscript'].includes(n.tag))return;
  if(n instanceof Slot&&shadowHosts.has(n.getRootNode())){
   for(const child of n.assignedNodes({flatten:true}))walk(child,parent);
   return
  }
  let a={...n.attrs,'data-frost':String(n.uid)};
  if(n.tag==='input'||n.tag==='textarea')a.value=n.value;
  if(n.followEnd)a['data-frost-end']='1';
  a.style=styleAttribute(n);
  if(n.tag==='video'||n.tag==='audio'){
   if(mediaAddress(n)&&n.paused)a["data-frost-paused"]="";
   a.src=mediaAddress(n)||a.src||n.querySelector('source')?.getAttribute('src')||'';
   out.push([parent,n.tag,a,'']);return
  }
  if(n.tag==='svg'||n.tag==='canvas'){
   const data=measuring?'':graphic(n);
   if(data.length<=262144)out.push([parent,n.tag,a,data]);
   return
  }
  let i=out.push([parent,n.tag,a,'']);
  for(let x of (shadowTrees.get(n)??n).childNodes)walk(x,i)
 }
 walk(document.body,0);
 return out
}
function snapshot(){
 return JSON.stringify([document.title,paintRows(),logs.splice(0),nextDelay(),formNavigation,collectSheets()])
}
function collectSheets(){
 const root=document.documentElement;
 const sheets=root?[{root:{...root.attrs,style:styleAttribute(root)}}]:[];
 function collect(n){
  if(n.tag==='style'||n.tag==='link'){
   if(n.disabled||(n.attrs.media&&!__matchMedia(n.attrs.media)))return;
   if(n.tag==='style')sheets.push(n.textContent);
   else if(n.attrs.rel?.toLowerCase()==='stylesheet'&&n.attrs.href)sheets.push({href:n.attrs.href})
  }
  else for(const child of n.childNodes)collect(child)
 }
 collect(document);
 return sheets
}
// Keep inline declarations on the element's style attribute. A component may
// override the public style accessor without changing the engine's CSS input.
const inlineStyles=new WeakMap();
function inlineStyle(el){
 let style=inlineStyles.get(el);
 if(style)return style;
 const key=k=>k.startsWith('--')?k:k.toLowerCase();
 const dashed=k=>k.replace(/[A-Z]/g,c=>'-'+c.toLowerCase());
 function entries(){
  const props=new Map();
  for(const part of (el.attrs.style||'').split(/;(?![^()]*\))/)){
   const i=part.indexOf(':');
   if(i>0)props.set(key(part.slice(0,i).trim()),part.slice(i+1).trim())
  }
  return props
 }
 const api={
  get cssText(){return el.attrs.style||''},
  set cssText(v){el.setAttribute('style',v??'')},
  get length(){return entries().size},
  item(i){return [...entries().keys()][i]??''},
  getPropertyValue(k){return (entries().get(key(String(k)))||'').replace(/\s*!important$/i,'')},
  getPropertyPriority(k){return /!important$/i.test(entries().get(key(String(k)))||'')?'important':''},
  setProperty(k,v,priority=''){
   k=key(String(k));v=String(v??'');
   const props=entries();
   if(!v){if(!props.delete(k))return}
   else{
    if(priority&&!/^important$/i.test(priority))return;
    props.set(k,v+(priority?' !important':''))
   }
   this.cssText=[...props].map(([k,v])=>k+':'+v+';').join('')
  },
  removeProperty(k){const old=this.getPropertyValue(k);this.setProperty(k,'');return old}
 };
 style=new Proxy(api,{
  get(t,k){return typeof k!=='string'||k in t?t[k]:/^\d+$/.test(k)?t.item(+k):t.getPropertyValue(dashed(k))},
  set(t,k,v){if(typeof k!=='string'||k in t)t[k]=v;else t.setProperty(dashed(k),v);return true}
 });
 inlineStyles.set(el,style);
 return style
}
function styleAttribute(node){return node.attrs.style||''}

globalThis.DOMRect=class DOMRect{
 constructor(x=0,y=0,width=0,height=0){Object.assign(this,{x,y,width,height})}
 get left(){return Math.min(this.x,this.x+this.width)}
 get top(){return Math.min(this.y,this.y+this.height)}
 get right(){return Math.max(this.x,this.x+this.width)}
 get bottom(){return Math.max(this.y,this.y+this.height)}
 toJSON(){const {x,y,width,height,left,top,right,bottom}=this;return {x,y,width,height,left,top,right,bottom}}
};
let measurements=null;
function invalidateLayout(n){
 if(measurements&&n.isConnected)measurements=null
}
function measure(n){
 if(!n.isConnected||!document.body)return;
 if(!measurements){
  const rows=paintRows(true);
  const result=JSON.parse(__computed(JSON.stringify([rows,collectSheets()]),true));
  measurements=new Map();
  for(const [id,style,rect] of result)measurements.set(nodes[+id],{style,rect})
 }
 return measurements.get(n)
}
globalThis.getComputedStyle=function getComputedStyle(element){
 if(!(element instanceof Element)||element.nodeType!==1)throw TypeError('Expected Element');
 const chain=[];
 for(let n=element;n?.nodeType===1;n=n.parentNode)chain.push(n);
 chain.reverse();
 let declarations;
 if((element===document.documentElement&&measurements)||measure(element)){
  if(!measurements.has(document.documentElement)){
   const root=document.documentElement;
   const [style]=JSON.parse(__computed(JSON.stringify([[[0,root.tag,root.attrs,'']],collectSheets()])));
   measurements.set(root,{style})
  }
  declarations=chain.map(n=>measurements.get(n)?.style??'')
 }else{
  const rows=chain.map((n,i)=>[i,n.tag,{...n.attrs,style:styleAttribute(n)},'']);
  declarations=JSON.parse(__computed(JSON.stringify([rows,collectSheets()])));
 }
 let font=16;
 const inherited={},values=Object.create(null);
 for(let i=0;i<declarations.length;i++){
  const local=Object.create(null);
  for(const entry of declarations[i].split(';')){
   const colon=entry.indexOf(':');
   if(colon>0)local[entry.slice(0,colon)]=entry.slice(colon+1)
  }
  const size=local['font-size'];
  if(size?.endsWith('%'))font*=parseFloat(size)/100;
  else if(size?.endsWith('em'))font*=parseFloat(size);
  else if(size?.endsWith('px'))font=parseFloat(size);
  for(const key of ['color','font-weight','font-family','font-style','visibility','text-align','line-height'])
   if(local[key]!==undefined&&local[key]!=='inherit')inherited[key]=local[key];
  if(i===declarations.length-1)Object.assign(values,inherited,local)
 }
 values['font-size']=font+'px';
 // Expose the four longhands even when the stylesheet only supplied
 // a shorthand. The initial margin and padding of each side is zero.
 for(const name of ['margin','padding']){
  const sides=['top','right','bottom','left'];
  const lengths=(values[name]||'0px').trim().split(/\s+/);
  const [top,right=top,bottom=top,left=right]=lengths;
  for(const [index,length] of [top,right,bottom,left].entries()){
   const key=name+'-'+sides[index];
   const value=values[key]??length;
   values[key]=value==='0'||value==='initial'||value==='unset'?'0px':value
  }
 }
 const result={getPropertyValue(name){return values[String(name).toLowerCase()]??''}};
 for(const [key,value] of Object.entries(values)){
  result[key]=value;
  result[key.replace(/-([a-z])/g,(_,c)=>c.toUpperCase())]=value
 }
 return result
};
Date.prototype.toLocaleDateString??=function(){return this.toDateString()};
const originalTime=Date.prototype.toLocaleTimeString;
Date.prototype.toLocaleTimeString=function(locale,opts){
 if(opts?.hour==='2-digit'&&opts?.minute==='2-digit'&&!opts.second&&!opts.timeZone)
  return [this.getHours(),this.getMinutes()].map(x=>String(x).padStart(2,'0')).join(':');
 return originalTime?originalTime.call(this,locale,opts):this.toTimeString()
};
String.prototype.localeCompare??=function(s){return this<s?-1:this>s?1:0};
Object.defineProperty(Element.prototype,'innerHTML',{
 configurable:true,
 set(v){
  this.replaceChildren();
  appendRows(this,JSON.parse(__fragment(String(v))))
 },
 get(){
  const esc=s=>s.replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;');
  return this.childNodes.map(n=>n.nodeType===8?'<!--'+n.data+'-->':n.nodeType===7?'<?'+n.target+' '+n.data+'>':n.tag==='#text'?esc(n.data):'<'+n.tag+Object.entries(n.attrs).map(([k,v])=>' '+k+'="'+esc(v)+'"').join('')+'>'+n.innerHTML+'</'+n.tag+'>').join('')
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

// Compare DOM boundary points, including a point in an ancestor's child list.
function pointOrder(a,i,b,j){
 if(a===b)return Math.sign(i-j);
 const left=[],right=[];
 for(let n=a;n;n=n.parentNode)left.push(n);
 for(let n=b;n;n=n.parentNode)right.push(n);
 if(left.at(-1)!==right.at(-1))throw new DOMException('Different trees','WrongDocumentError');
 let parent;
 while(left.length&&right.length&&left.at(-1)===right.at(-1)){parent=left.pop();right.pop()}
 const x=parent.childNodes.indexOf(left.at(-1)),y=parent.childNodes.indexOf(right.at(-1));
 if(!left.length)return i<=y?-1:1;
 if(!right.length)return j<=x?1:-1;
 return Math.sign(x-y)
}
function boundarySize(node){return node instanceof CharacterData?node.length:node.childNodes.length}
function boundaryOffset(node,value){
 if(!(node instanceof Node))throw TypeError('Expected Node');
 const offset=Number(value)>>>0;
 if(offset>boundarySize(node))throw new DOMException('Invalid offset','IndexSizeError');
 return offset
}
function adjacentBoundary(node,after){
 if(!node.parentNode)throw new DOMException('Node has no parent','InvalidNodeTypeError');
 return [node.parentNode,node.parentNode.childNodes.indexOf(node)+Number(after)]
}
globalThis.Range=class Range{
 static START_TO_START=0;static START_TO_END=1;static END_TO_END=2;static END_TO_START=3;
 #start=[document,0];#end=[document,0];
 get startContainer(){return this.#start[0]}
 get startOffset(){return this.#start[1]}
 get endContainer(){return this.#end[0]}
 get endOffset(){return this.#end[1]}
 get collapsed(){return this.startContainer===this.endContainer&&this.startOffset===this.endOffset}
 get commonAncestorContainer(){
  for(let n=this.startContainer;n;n=n.parentNode)if(n.contains(this.endContainer))return n;
  return null
 }
 setStart(node,index){
  const next=[node,boundaryOffset(node,index)];
  if(node.getRootNode()!==this.endContainer.getRootNode()||pointOrder(...next,...this.#end)>0)this.#end=next;
  this.#start=next
 }
 setEnd(node,index){
  const next=[node,boundaryOffset(node,index)];
  if(node.getRootNode()!==this.startContainer.getRootNode()||pointOrder(...next,...this.#start)<0)this.#start=next;
  this.#end=next
 }
 setStartBefore(n){this.setStart(...adjacentBoundary(n,false))}
 setStartAfter(n){this.setStart(...adjacentBoundary(n,true))}
 setEndBefore(n){this.setEnd(...adjacentBoundary(n,false))}
 setEndAfter(n){this.setEnd(...adjacentBoundary(n,true))}
 selectNode(n){this.setStartBefore(n);this.setEndAfter(n)}
 selectNodeContents(n){this.setStart(n,0);this.setEnd(n,boundarySize(n))}
 collapse(toStart=false){if(toStart)this.#end=this.#start;else this.#start=this.#end}
 cloneRange(){const r=new Range();r.#start=this.#start;r.#end=this.#end;return r}
 comparePoint(n,i){
  const p=[n,boundaryOffset(n,i)];
  return pointOrder(...p,...this.#start)<0?-1:pointOrder(...p,...this.#end)>0?1:0
 }
 isPointInRange(n,i){return n.getRootNode()===this.startContainer.getRootNode()&&this.comparePoint(n,i)===0}
 intersectsNode(n){
  if(n.getRootNode()!==this.startContainer.getRootNode())return false;
  return !n.parentNode||(pointOrder(...adjacentBoundary(n,false),...this.#end)<0&&pointOrder(...adjacentBoundary(n,true),...this.#start)>0)
 }
 createContextualFragment(markup){
  const fragment=(this.startContainer.ownerDocument??this.startContainer).createDocumentFragment();
  fragment.innerHTML=String(markup);return fragment
 }
 toString(){
  if(this.collapsed)return '';
  let result='';
  const visit=n=>{
   if(n instanceof Text){
    const from=n===this.startContainer?this.startOffset:0;
    const to=n===this.endContainer?this.endOffset:n.length;
    result+=n.data.slice(from,to)
   }else for(const child of n.childNodes)if(this.intersectsNode(child))visit(child)
  };
  visit(this.commonAncestorContainer);return result
 }
};
Document.prototype.createRange=function(){const r=new Range();r.setStart(this,0);r.collapse(true);return r};

// Legacy event creation and constructor lookup used by browser polyfills.
globalThis.EventTarget=Events;
globalThis.Element=Element;
document.createEvent=type=>{
 const EventClass=[CustomEvent,MouseEvent,KeyboardEvent,FocusEvent,UIEvent,WheelEvent,AnimationEvent].find(C=>C.name===type)??(type==='CustomEvent'?CustomEvent:Event);
 const event=new EventClass('');
 event.initCustomEvent=(name,bubbles,cancelable,detail)=>{
  event.initEvent(name,bubbles,cancelable);event.detail=detail
 };
 event.initEvent=(name,bubbles=false,cancelable=false)=>{
  Object.assign(event,{type:String(name),bubbles,cancelable,defaultPrevented:false,stopped:false})
 };
 return event
};
globalThis.UIEvent=class UIEvent extends Event{
 constructor(type,opts={}){super(type,{view:null,detail:0,...opts})}
};
class ModifierEvent extends UIEvent{
 constructor(type,opts={}){super(type,{ctrlKey:false,shiftKey:false,altKey:false,metaKey:false,...opts})}
 getModifierState(name){
  const key={Control:'ctrlKey',Shift:'shiftKey',Alt:'altKey',Meta:'metaKey'}[name];
  return key?!!this[key]:false
 }
}
globalThis.KeyboardEvent=class KeyboardEvent extends ModifierEvent{
 static DOM_KEY_LOCATION_STANDARD=0;static DOM_KEY_LOCATION_LEFT=1;
 static DOM_KEY_LOCATION_RIGHT=2;static DOM_KEY_LOCATION_NUMPAD=3;
 constructor(type,opts={}){super(type,{key:'',code:'',location:0,repeat:false,isComposing:false,keyCode:0,charCode:0,...opts})}
};
globalThis.MouseEvent=class MouseEvent extends ModifierEvent{
 constructor(type,opts={}){super(type,{clientX:0,clientY:0,screenX:0,screenY:0,buttons:0,relatedTarget:null,...opts})}
 get x(){return this.clientX}
 get y(){return this.clientY}
};
globalThis.WheelEvent=class WheelEvent extends MouseEvent{
 static DOM_DELTA_PIXEL=0;static DOM_DELTA_LINE=1;static DOM_DELTA_PAGE=2;
 constructor(type,opts={}){super(type,{deltaX:0,deltaY:0,deltaZ:0,deltaMode:0,...opts})}
};
globalThis.FocusEvent=class FocusEvent extends UIEvent{
 constructor(type,opts={}){super(type,{relatedTarget:null,...opts})}
};
globalThis.AnimationEvent=class AnimationEvent extends Event{
 constructor(type,opts={}){super(type,{animationName:'',elapsedTime:0,pseudoElement:'',...opts})}
};

globalThis.CustomEvent=class extends Event{
 constructor(type,opts={}){super(type,opts);this.detail=opts.detail??null}
};

// Same-realm ports for scheduler tasks. Only JSON-compatible payloads are cloned.
globalThis.MessagePort=class extends Events{
 #pending=[]; #enabled=false; #queued=false; #handler=null; #other=null;
 static pair(){
  const a=new MessagePort(),b=new MessagePort();
  a.#other=b;b.#other=a;return [a,b]
 }
 get onmessage(){return this.#handler}
 set onmessage(fn){this.#handler=fn;this.start()}
 start(){this.#enabled=true;this.#schedule()}
 close(){
  if(this.#other)this.#other.#other=null;
  this.#other=null;this.#pending.length=0;this.#enabled=false
 }
 postMessage(data){
  const peer=this.#other;
  if(!peer)return;
  if(peer.#pending.length>=256)throw Error('MessagePort queue full');
  peer.#pending.push(data===undefined?undefined:JSON.parse(JSON.stringify(data)));
  peer.#schedule()
 }
 #schedule(){
  if(!this.#enabled||this.#queued||!this.#pending.length)return;
  this.#queued=!!setTimeout(()=>{
   this.#queued=false;
   if(!this.#enabled||!this.#pending.length)return;
   this.dispatchEvent(new Event('message',{data:this.#pending.shift()}));
   this.#schedule()
  },0)
 }
};
globalThis.MessageChannel=class{
 constructor(){[this.port1,this.port2]=MessagePort.pair()}
};

// A small default stream controller for streamed document bootstrap data.
globalThis.ReadableStream=class {
 #queue=[]; #pending=[]; #closed=false; #failure; #reader=null;
 #pull; #pulling=false; #cancel;
 #demand(){
  if(!this.#pull||this.#pulling||this.#closed||!this.#pending.length)return;
  this.#pulling=true;
  this.#pull().then(()=>{this.#pulling=false;this.#demand()})
 }
 constructor(source={}){
  const sink={
   enqueue:value=>{
    if(this.#closed)throw new TypeError('Stream closed');
    const waiter=this.#pending.shift();
    if(waiter)waiter.resolve({value,done:false});else this.#queue.push(value)
   },
   close:()=>{this.#closed=true;for(const w of this.#pending.splice(0))w.resolve({done:true})},
   error:e=>{this.#failure=e;this.#closed=true;this.#queue=[];for(const w of this.#pending.splice(0))w.reject(e)}
  };
  Object.defineProperty(sink,"desiredSize",{get:()=>this.#closed?0:1-this.#queue.length});
  const started=Promise.resolve(source.start?.(sink)).catch(sink.error);
  if(source.pull)this.#pull=async()=>{
   await started;
   if(!this.#closed)try{await source.pull(sink)}catch(e){sink.error(e)}
  };
  if(source.cancel)this.#cancel=reason=>source.cancel(reason)
 }
 get locked(){return !!this.#reader}
 getReader(){
  if(this.locked)throw new TypeError('Stream locked');
  const reader={
   read:()=>{
    if(this.#reader!==reader)return Promise.reject(new TypeError('Reader released'));
    streamRead.get(this)?.();
    if(this.#failure!==undefined)return Promise.reject(this.#failure);
    if(this.#queue.length)return Promise.resolve({value:this.#queue.shift(),done:false});
    if(this.#closed)return Promise.resolve({done:true});
    return new Promise((resolve,reject)=>{
     this.#pending.push({resolve,reject});
     this.#demand()
    })
   },
   cancel:async reason=>{
    if(this.#reader!==reader)throw TypeError('Reader released');
    streamRead.get(this)?.();this.#queue=[];
    if(this.#closed)return;
    this.#closed=true;
    for(const w of this.#pending.splice(0))w.resolve({done:true});
    await this.#cancel?.(reason)
   },
   releaseLock:()=>{if(this.#pending.length)throw new TypeError('Pending read');if(this.#reader===reader)this.#reader=null}
  };
  return this.#reader=reader
 }
 pipeThrough(pair){
  const reader=this.getReader(),writer=pair.writable.getWriter();
  (async()=>{try{for(;;){const {done,value}=await reader.read();if(done)break;await writer.write(value)}
   await writer.close()}catch(e){writer.abort(e)}finally{reader.releaseLock()}})();
  return pair.readable
 }
};
// UTF-8 state persists across chunks. An invalid continuation starts a new
// sequence, so an ASCII byte after a broken sequence is never discarded.
globalThis.TextDecoder=class TextDecoder{
 #need=0; #point=0; #lo=128; #hi=191; #first=true; #fatal; #ignoreBOM;
 constructor(label='utf-8',options={}){
  if(!['utf-8','utf8','unicode-1-1-utf-8','unicode11utf8','unicode20utf8','x-unicode20utf8'].includes(String(label).trim().toLowerCase()))
   throw new RangeError('Unsupported encoding');
  this.#fatal=!!options?.fatal;this.#ignoreBOM=!!options?.ignoreBOM
 }
 get encoding(){return 'utf-8'}
 get fatal(){return this.#fatal}
 get ignoreBOM(){return this.#ignoreBOM}
 decode(input=new Uint8Array(),options={}){
  const bytes=ArrayBuffer.isView(input)?new Uint8Array(input.buffer,input.byteOffset,input.byteLength):
   input instanceof ArrayBuffer?new Uint8Array(input):null;
  if(!bytes)throw new TypeError('Expected BufferSource');
  let result='';
  const emit=point=>{
   if(!this.#first||this.#ignoreBOM||point!==0xfeff)result+=String.fromCodePoint(point);
   this.#first=false
  };
  const invalid=()=>{
   this.#need=0;this.#lo=128;this.#hi=191;
   if(this.#fatal){this.#first=true;throw new TypeError('Invalid UTF-8')}
   emit(0xfffd)
  };
  for(const byte of bytes){
   if(this.#need){
    if(byte>=this.#lo&&byte<=this.#hi){
     this.#lo=128;this.#hi=191;
     this.#point=(this.#point<<6)|(byte&63);
     if(!--this.#need)emit(this.#point);
     continue
    }
    invalid()
   }
   if(byte<128)emit(byte);
   else if(byte<194||byte>244)invalid();
   else{
    this.#need=byte<224?1:byte<240?2:3;
    this.#point=byte&(63>>this.#need);
    if(byte===224)this.#lo=160;
    if(byte===237)this.#hi=159;
    if(byte===240)this.#lo=144;
    if(byte===244)this.#hi=143
   }
  }
  if(!options?.stream){
   if(this.#need)invalid();
   this.#first=true
  }
  return result
 }
};
globalThis.TextDecoderStream=class TextDecoderStream{
 #decoder;
 get encoding(){return this.#decoder.encoding}
 get fatal(){return this.#decoder.fatal}
 get ignoreBOM(){return this.#decoder.ignoreBOM}
 constructor(...args){
  const decoder=this.#decoder=new TextDecoder(...args);
  let sink;
  this.readable=new ReadableStream({start(controller){sink=controller}});
  const decode=(chunk,stream)=>{
   try{
    const text=decoder.decode(chunk,{stream});
    if(text)sink.enqueue(text);
    if(!stream)sink.close()
   }catch(error){sink.error(error);throw error}
  };
  this.writable={getWriter:()=>({write:chunk=>decode(chunk,true),close:()=>decode(undefined,false),abort:sink.error})}
 }
};
globalThis.TextEncoder=class{
 get encoding(){return 'utf-8'}
 encode(text=''){
  const bytes=[];
  for(const ch of String(text)){
   let n=ch.codePointAt(0);
   if(n>=0xd800&&n<=0xdfff)n=0xfffd;
   if(n<128)bytes.push(n);
   else if(n<2048)bytes.push(192|(n>>6),128|(n&63));
   else if(n<65536)bytes.push(224|(n>>12),128|((n>>6)&63),128|(n&63));
   else bytes.push(240|(n>>18),128|((n>>12)&63),128|((n>>6)&63),128|(n&63))
  }
  return new Uint8Array(bytes)
 }
};
globalThis.TextEncoderStream=class{
 constructor(){
  let output;
  const encoder=new TextEncoder();
  this.readable=new ReadableStream({start(sink){output=sink}});
  this.writable={getWriter:()=>({write:t=>output.enqueue(encoder.encode(t)),close:output.close,abort:output.error})}
 }
};
globalThis.performance={timing:__navigation??{},timeOrigin:__navigation?.navigationStart??Date.now(),now(){return Date.now()-this.timeOrigin}};

globalThis.NodeFilter=Object.freeze({
 FILTER_ACCEPT:1,FILTER_REJECT:2,FILTER_SKIP:3,SHOW_ALL:0xffffffff,SHOW_ELEMENT:1,
 SHOW_ATTRIBUTE:2,SHOW_TEXT:4,SHOW_CDATA_SECTION:8,SHOW_PROCESSING_INSTRUCTION:64,
 SHOW_COMMENT:128,SHOW_DOCUMENT:256,SHOW_DOCUMENT_TYPE:512,SHOW_DOCUMENT_FRAGMENT:1024
});
globalThis.TreeWalker=class{
 constructor(root,whatToShow=0xffffffff,filter=null){
  this.root=this.currentNode=root;this.whatToShow=whatToShow>>>0;this.filter=filter
 }
 #test(n){
  if(!(this.whatToShow&(1<<(n.nodeType-1))))return NodeFilter.FILTER_SKIP;
  if(!this.filter)return NodeFilter.FILTER_ACCEPT;
  return typeof this.filter==='function'?this.filter(n):this.filter.acceptNode(n)
 }
 parentNode(){
  for(let n=this.currentNode;n&&n!==this.root;){
   n=n.parentNode;
   if(n&&this.#test(n)===1)return this.currentNode=n
  }
  return null
 }
 nextNode(){
  let n=this.currentNode;
  let descend=true;
  for(;;){
   if(descend&&n.firstChild)n=n.firstChild;
   else{
    while(n&&n!==this.root&&!n.nextSibling)n=n.parentNode;
    if(!n||n===this.root)return null;
    n=n.nextSibling
   }
   const result=this.#test(n);
   if(result===1)return this.currentNode=n;
   descend=result!==2
  }
 }
};
Document.prototype.createTreeWalker=function(...args){return new TreeWalker(...args)};
Object.assign(globalThis,{Element,EventTarget:Events});

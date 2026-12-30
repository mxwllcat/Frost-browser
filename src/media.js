// Media is scoped to one worker. Object URLs are resolved exclusively by
// media elements in this realm and never turned into network requests.
const mediaURLs=new Map(), mediaElements=new Map(), mediaIDs=new WeakMap();
let mediaSequence=0;
function mediaAddress(element){
 const id=mediaIDs.get(element);
 return id?'blob:glacier/'+id:''
}
// Delegate media keys to the document when it has registered an action.
// This makes start possible before a page has even attached a MediaSource.
const mediaHandlers=new Map();
globalThis.MediaMetadata=class MediaMetadata{
 constructor(init={}){
  this.title=String(init.title??'');this.album=String(init.album??'');this.artist=String(init.artist??'');
  this.artwork=Array.from(init.artwork??[],image=>({...image,src:new URL(image.src,document.baseURI).href}))
 }
};
globalThis.MediaSession=class MediaSession{
 metadata=null;
 playbackState='none';
 setActionHandler(action,handler){
  const name=String(action);
  if(!['play','pause','seekbackward','seekforward','seekto','stop','nexttrack','previoustrack'].includes(name))
   throw mediaError('NotSupportedError','Unknown media action');
  if(handler==null){mediaHandlers.delete(name);return}
  if(typeof handler!=='function')throw TypeError('Expected an action handler');
  mediaHandlers.set(name,handler)
 }
};
navigator.mediaSession=new MediaSession();
function toggleMedia(id){
 // A keyboard media action targets the playing element first, then the
 // first connected track. The page retains ownership of play/pause events.
 const candidates=[...mediaElements.values()].filter(node=>node.isConnected);
 const node=id>0&&id<=4?mediaElements.get(id):candidates.find(node=>!node.paused)??candidates[0];
 if(id===5||id===6){
  const action=id===5?'seekbackward':'seekforward';
  const handler=mediaHandlers.get(action);
  if(handler)Promise.resolve(handler({action,seekOffset:5})).catch(console.error);
  else if(node){
   const t=Math.max(0,node.currentTime+(id===5?-5:5));
   node.currentTime=Number.isFinite(node.duration)?Math.min(t,node.duration):t
  }
  return
 }
 if(globalThis.__traceJS)console.log('media key',id,candidates.length,node?.paused);
 if(!id){
  const action=node?node.paused?'play':'pause':navigator.mediaSession.playbackState==='playing'?'pause':'play';
  const handler=mediaHandlers.get(action);
  if(handler){
   Promise.resolve(handler({action})).catch(console.error);
   return
  }
 }
 if(node){
  if(node.paused)node.play().catch(console.error);else node.pause();
  return
 }
 if(!id){
  // A scripted player may own an element before assigning its source.
  // Route Space through that element's focusable container so delegated
  // keyboard handlers can attach MediaSource in response to the gesture.
  const init={key:' ',code:'Space',keyCode:32,which:32,bubbles:true,cancelable:true,composed:true};
  const videos=document.querySelectorAll('video');
  const video=videos.length===1?videos[0]:null;
  const target=video?.closest('[tabindex]')??video??document.activeElement??document.body;
  if(video)target.focus();
  target.dispatchEvent(new KeyboardEvent('keydown',init));
  // Key release is a separate task, after the keydown microtasks.
  setTimeout(()=>target.dispatchEvent(new KeyboardEvent('keyup',init)),0)
 }
}
function mediaError(name,message){return new DOMException(message,name)}
function mediaEvent(target,name){
 if(globalThis.__traceJS&&target instanceof MediaElement&&!['timeupdate','volumechange'].includes(name)){
  const r=target.buffered;
  console.log('media event',name,target.currentTime,target.duration,target.readyState,r.length?r.end(r.length-1):0)
 }
 target.dispatchEvent(new Event(name))
}
function timeRanges(values){
 const read=(i,k)=>{
  if(!Number.isInteger(i)||i<0||i>=values.length)throw mediaError('IndexSizeError','Invalid time range');
  return values[i][k]
 };
 return Object.freeze({length:values.length,start:i=>read(i,0),end:i=>read(i,1)})
}
class Buffers extends Events{
 #list=[];
 get length(){return this.#list.length}
 [Symbol.iterator](){return this.#list[Symbol.iterator]()}
 add(item){
  Object.defineProperty(this,this.length,{configurable:true,value:item});
  this.#list.push(item);
  setTimeout(()=>mediaEvent(this,'addsourcebuffer'),0)
 }
 remove(item){
  const i=this.#list.indexOf(item);
  if(i<0)throw mediaError('NotFoundError','Unknown source buffer');
  this.#list.splice(i,1);
  delete this[this.length];
  for(let k=i;k<this.length;k++)Object.defineProperty(this,k,{configurable:true,value:this.#list[k]});
  setTimeout(()=>mediaEvent(this,'removesourcebuffer'),0)
 }
}
const mediaState=new WeakMap(), bufferState=new WeakMap(), elementState=new WeakMap();
function mediaStateFor(element){
 if(!elementState.has(element))elementState.set(element,{paused:true,time:0,volume:1,muted:false,ready:0,ended:false});
 return elementState.get(element)
}
function bufferCall(buffer,op,mime='',bytes=null,x=0,y=0){
 const ref=bufferState.get(buffer);
 if(!ref||!ref.id)throw mediaError('InvalidStateError','SourceBuffer removed');
 return __media(op,ref.id,ref.index,mime,bytes,x,y)
}
// A player can append audio and video independently. The element has
// playable data only where all active tracks overlap.
function playableRanges(source){
 if(!source||!source.activeSourceBuffers.length)return timeRanges([]);
 const tracks=Array.from(source.activeSourceBuffers,b=>b.buffered);
 if(tracks.some(r=>!r.length))return timeRanges([]);
 const end=Math.max(...tracks.map(r=>r.end(r.length-1)));
 let common=[[0,end]];
 for(const ranges of tracks){
  const next=[];
  let i=0,j=0;
  while(i<common.length&&j<ranges.length){
   const start=Math.max(common[i][0],ranges.start(j));
   const stop=source.readyState==='ended'&&j===ranges.length-1?end:ranges.end(j);
   const finish=Math.min(common[i][1],stop);
   if(start<finish)next.push([start,finish]);
   if(common[i][1]<=stop)i++;else j++
  }
  common=next
 }
 return timeRanges(common)
}
function notifyProgress(buffer){
 const source=bufferState.get(buffer).owner;
 const state=mediaState.get(source),el=mediaElements.get(state.id);
 if(!el)return;
 const ranges=buffer.buffered;
 if(ranges.length){
  const end=ranges.end(ranges.length-1);
  if(Number.isNaN(state.duration)||end>state.duration){
   state.duration=end;mediaEvent(el,'durationchange')
  }
 }
 mediaEvent(el,'progress')
}
function runUpdate(buffer,op,bytes,start,end){
 const state=bufferState.get(buffer);
 if(buffer.updating)throw mediaError('InvalidStateError','Busy buffer');
 if(bufferCall(buffer,op,'',bytes,start,end)!==1)throw mediaError('QuotaExceededError','Segment rejected');
 state.pending=true;
 setTimeout(()=>{
  if(!state.pending||!state.id)return;
  mediaEvent(buffer,'updatestart');
  const complete=()=>{
   if(!state.pending||!state.id)return;
   if(bufferCall(buffer,'busy')===1){setTimeout(complete,16);return}
   state.pending=false;
   if(op==='append')notifyProgress(buffer);
   mediaEvent(buffer,'update');
   mediaEvent(buffer,'updateend')
  };
  complete()
 },0)
}
globalThis.SourceBuffer=class SourceBuffer extends Events{
 constructor(owner,index){
  super();
  if(!mediaState.has(owner))throw TypeError('Illegal constructor');
  bufferState.set(this,{owner,id:mediaState.get(owner).id,index,pending:false,offset:0})
 }
 get updating(){return bufferState.get(this).pending}
 get buffered(){
  const pairs=[],count=bufferCall(this,'ranges','',null,-1);
  for(let i=0;i<count;i++)pairs.push([bufferCall(this,'ranges','',null,i,0),bufferCall(this,'ranges','',null,i,1)]);
  return timeRanges(pairs)
 }
 get timestampOffset(){return bufferState.get(this).offset}
 set timestampOffset(t){
  if(this.updating||bufferCall(this,'offset','',null,Number(t))!==1)throw mediaError('InvalidStateError','Invalid offset');
  bufferState.get(this).offset=Number(t)
 }
 appendBuffer(data){
  const bytes=requestBody(data);
  if(!(bytes instanceof ArrayBuffer))throw TypeError('Expected BufferSource');
  runUpdate(this,'append',bytes)
 }
 remove(start,end){
  if(!(start>=0&&end>start))throw TypeError('Invalid interval');
  runUpdate(this,'remove',null,Number(start),Number(end))
 }
 abort(){
  const state=bufferState.get(this);
  if(bufferCall(this,'abort')!==1)throw mediaError('InvalidStateError','Cannot abort');
  if(state.pending){
   state.pending=false;mediaEvent(this,'abort');mediaEvent(this,'updateend')
  }
 }
};
globalThis.MediaSource=class MediaSource extends Events{
 constructor(){
  super();this.sourceBuffers=new Buffers();this.activeSourceBuffers=new Buffers();
  mediaState.set(this,{state:'closed',id:0,duration:NaN})
 }
 static isTypeSupported(type){return __media('supports',0,0,String(type).trim())===1}
 get readyState(){return mediaState.get(this).state}
 get duration(){return mediaState.get(this).duration}
 set duration(value){
  const state=mediaState.get(this);
  if(state.state!=='open'||[...this.sourceBuffers].some(s=>s.updating))throw mediaError('InvalidStateError','MediaSource busy');
  const seconds=Number(value);
  if(!(seconds>=0)||__media('duration',state.id,0,'',null,seconds)!==1)throw TypeError('Invalid duration');
  if(state.duration===seconds)return;
  state.duration=seconds;
  const el=mediaElements.get(state.id);
  if(el)mediaEvent(el,'durationchange')
 }
 addSourceBuffer(type){
  const state=mediaState.get(this);
  if(state.state!=='open')throw mediaError('InvalidStateError','Source closed');
  if(!MediaSource.isTypeSupported(type))throw mediaError('NotSupportedError','Unsupported type');
  const occupied=new Set([...this.sourceBuffers].map(b=>bufferState.get(b).index));
  let index=0;while(occupied.has(index))index++;
  if(__media('add',state.id,index,String(type))!==1)throw mediaError('QuotaExceededError','Source buffer limit');
  if(globalThis.__traceJS)console.log('media buffer',index,String(type).slice(0,128));
  const b=new SourceBuffer(this,index);
  this.sourceBuffers.add(b);this.activeSourceBuffers.add(b);
  return b
 }
 removeSourceBuffer(b){
  if(![...this.sourceBuffers].includes(b))throw mediaError('NotFoundError','Unknown buffer');
  if(bufferCall(b,'drop')!==1)throw mediaError('InvalidStateError','Cannot remove buffer');
  bufferState.get(b).id=0;
  this.activeSourceBuffers.remove(b);this.sourceBuffers.remove(b)
 }
 endOfStream(reason){
  const state=mediaState.get(this);
  if(state.state!=='open'||[...this.sourceBuffers].some(b=>b.updating))throw mediaError('InvalidStateError','MediaSource busy');
  if(reason!==undefined&&reason!=='network'&&reason!=='decode')throw TypeError('Invalid reason');
  if(__media('end',state.id,0,'',null,reason==='network'?1:reason==='decode'?2:0)!==1)throw mediaError('InvalidStateError','Cannot end stream');
  state.state='ended';mediaEvent(this,'sourceended')
 }
};
URL.createObjectURL=object=>{
 if(!mediaState.has(object))throw TypeError('Expected MediaSource');
 const url='blob:'+location.origin+'/'+(++mediaSequence)+'-'+Math.random().toString(36).slice(2);
 mediaURLs.set(url,object);return url
};
URL.revokeObjectURL=url=>{mediaURLs.delete(String(url))};
function detachMedia(el){
 const id=mediaIDs.get(el);
 if(!id)return;
 const element=mediaStateFor(el),src=element.source,state=mediaState.get(src);
 clearTimeout(element.timer);mediaIDs.delete(el);mediaElements.delete(id);
 if(globalThis.__traceJS)console.log('media detached',id,el.isConnected);
 __media('close',id);
 for(const b of [...src.sourceBuffers]){
  bufferState.get(b).id=0;
  src.sourceBuffers.remove(b);src.activeSourceBuffers.remove(b)
 }
 state.id=0;state.state='closed';
 element.waiting=element.seeking=false;element.lastEvent=0;element.size=0;
 element.url=null;element.attached=false;element.paused=true;element.ready=0;element.time=0;element.source=null;
 if(element.reject)element.reject(mediaError('AbortError','Source detached'));
 element.promise=null;element.reject=null;element.resolve=null;
 setTimeout(()=>mediaEvent(src,'sourceclose'),0)
}
function attachMedia(el){
 const s=mediaStateFor(el);
 if(s.url===el.attrs.src)return;
 detachMedia(el);
 s.url=el.attrs.src;s.ended=false;
 const src=mediaURLs.get(s.url);
 if(!src)return;
 const state=mediaState.get(src);
 let id=1;while(mediaElements.has(id))id++;
 if(id>4||state.id||__media('open',id)!==1){mediaEvent(el,'error');return}
 state.id=id;state.state='open';s.source=src;
 if(globalThis.__traceJS)console.log('media attached',id,el.tag,el.isConnected);
 mediaElements.set(id,el);mediaIDs.set(el,id);
 __media('mute',id,0,'',null,+el.muted);
 __media('volume',id,0,'',null,el.volume);
 setTimeout(()=>{
  if(s.source!==src)return;
  mediaEvent(src,'sourceopen');
  if(el.autoplay)el.play().catch(console.error)
 },0);
 const poll=()=>{
  if(s.source!==src)return;
  if(s.attached&&!el.isConnected){detachMedia(el);return}
  s.attached=el.isConnected;
  const time=__media('time',id);
  if(time<0){
   s.ended=time===-2;s.paused=true;
   s.reject?.(mediaError(s.ended?'AbortError':'NotSupportedError','Media pipeline stopped'));
   s.promise=s.resolve=s.reject=null;
   mediaEvent(el,s.ended?'ended':'error');
   return
  }
  const size=__media('dimensions',id);
  if(size>0&&size!==s.size){
   s.size=size;mediaEvent(el,'resize')
  }
  const ranges=el.buffered;
  if(globalThis.__traceJS&&Date.now()-(s.lastTrace??0)>=5000){
   s.lastTrace=Date.now();
   console.log('media clock',time,s.ready,s.paused,s.waiting??false,Array.from(src.activeSourceBuffers,b=>{
    const r=b.buffered;
    return r.length?[r.start(0),r.end(r.length-1)]:[]
   }).map(pair=>pair.join('-')).join(' / '))
  }
  let ahead=0;
  for(let i=0;i<ranges.length;i++){
   if(ranges.start(i)<=time+.05&&time<=ranges.end(i)){
    ahead=ranges.end(i)-time;break
   }
  }
  // Ignore the old pre-flush position briefly. A slow task may span
  // the seek and the first few frames, so never wait for an exact match.
  if(s.seeking&&Math.abs(time-s.time)>.25){
   if(Date.now()-s.seekStarted<2000){s.timer=setTimeout(poll,50);return}
   if(globalThis.__traceJS)console.log('media seek position',s.time,time)
  }
  // A slow JS task can span an entire segment. The first poll then
  // lands exactly at the buffer end even though frames were presented.
  // Exclude seeks: a position change alone does not confirm playback.
  const advancing=!s.paused&&!s.waiting&&!s.seeking&&time>s.time;
  const started=advancing&&s.resolve&&size>0;
  s.time=time;
  if(s.seeking){s.seeking=false;mediaEvent(el,'seeked')}
  if(!s.ready&&(ranges.length||advancing)){
   s.ready=1;mediaEvent(el,'loadedmetadata')
  }
  const drained=src.readyState==='ended';
  // Some live demuxers initially expose no ranges at all.
  const available=ahead>.025||(drained&&ahead>0)||(!ranges.length&&advancing);
  // EOS can arrive while paused at the last segment boundary. The sinks
  // must run to drain queued samples and send their final EOS messages.
  const resume=s.waiting&&!s.paused&&(available||drained);
  if(resume){
   if(__media('play',id)!==1){mediaEvent(el,'error');return}
   s.waiting=false
  }
  if(available||started){
   if(s.ready<2){s.ready=2;mediaEvent(el,'loadeddata')}
   if(s.ready<3){s.ready=3;mediaEvent(el,'canplay')}
   if(resume&&!s.resolve)mediaEvent(el,'playing')
   if(s.resolve&&!s.paused&&time>0){
    s.resolve();s.promise=s.resolve=s.reject=null;mediaEvent(el,'playing')
   }
  }
  if(!available&&!drained&&s.ready>=3&&!s.paused){
   // Freeze both clocks at an underrun. Otherwise late segments are
   // rendered against elapsed wall time and the decoder drops frames.
   if(__media('pause',id)===1){
    s.waiting=true;s.ready=2;mediaEvent(el,'waiting')
   }
  }
  if(Math.abs(time-(s.lastEvent??0))>.2){s.lastEvent=time;mediaEvent(el,'timeupdate')}
  s.timer=setTimeout(poll,s.paused?200:25)
 };
 s.timer=setTimeout(poll,25)
}
Object.defineProperties(HTMLVideoElement.prototype,{
 videoWidth:{get(){return (mediaStateFor(this).size??0)>>>16}},
 videoHeight:{get(){return (mediaStateFor(this).size??0)&65535}}
});
Object.defineProperties(MediaElement.prototype,{
 src:{configurable:true,get(){return this.attrs.src?__absoluteURL(this.attrs.src):''},set(v){this.setAttribute('src',v)}},
 currentSrc:{get(){return this.src}},
 seeking:{get(){return !!mediaStateFor(this).seeking}},
 paused:{get(){return mediaStateFor(this).paused}},
 ended:{get(){return mediaStateFor(this).ended}},
 readyState:{get(){return mediaStateFor(this).ready}},
 duration:{get(){return mediaStateFor(this).source?.duration??NaN}},
 seekable:{get(){
  const duration=this.duration;
  if(Number.isFinite(duration)&&duration>0)return timeRanges([[0,duration]]);
  return duration===Infinity?this.buffered:timeRanges([])
 }},
 currentTime:{get(){return mediaStateFor(this).time},set(value){
  const t=Number(value),id=mediaIDs.get(this);
  if(!Number.isFinite(t))throw TypeError('Invalid time');
  if(id&&__media('seek',id,0,'',null,Math.max(0,t))===1){
   const state=mediaStateFor(this);
   state.time=t;state.lastEvent=t;state.seeking=true;state.seekStarted=Date.now();mediaEvent(this,'seeking')
  }
 }},
 muted:{get(){return mediaStateFor(this).muted},set(v){
  mediaStateFor(this).muted=!!v;
  if(mediaIDs.has(this))__media('mute',mediaIDs.get(this),0,'',null,+!!v);
  mediaEvent(this,'volumechange')
 }},
 volume:{get(){return mediaStateFor(this).volume},set(value){
  const v=Number(value);
  if(!(v>=0&&v<=1))throw mediaError('IndexSizeError','Invalid volume');
  mediaStateFor(this).volume=v;
  if(mediaIDs.has(this))__media('volume',mediaIDs.get(this),0,'',null,v);
  mediaEvent(this,'volumechange')
 }},
 buffered:{get(){return playableRanges(mediaStateFor(this).source)}}
});
MediaElement.prototype.canPlayType=function(type){return MediaSource.isTypeSupported(type)?(String(type).includes('codecs=')?'probably':'maybe'):''};
MediaElement.prototype.load=function(){detachMedia(this);mediaStateFor(this).url=null;attachMedia(this)};
MediaElement.prototype.play=function(){
 attachMedia(this);
 const s=mediaStateFor(this),id=mediaIDs.get(this);
 if(!id||(!s.waiting&&__media('play',id)!==1))return Promise.reject(mediaError('NotSupportedError','Media source unavailable'));
 if(s.paused){
  s.paused=false;mediaEvent(this,'play');
  if(s.ready>=3)mediaEvent(this,'playing')
 }
 if(s.ready>=3)return Promise.resolve();
 return s.promise??=new Promise((resolve,reject)=>{s.resolve=resolve;s.reject=reject})
};
MediaElement.prototype.pause=function(){
 const s=mediaStateFor(this);
 if(s.paused)return;
 __media('pause',mediaIDs.get(this));s.paused=true;
 s.reject?.(mediaError('AbortError','Playback paused'));s.promise=s.resolve=s.reject=null;
 mediaEvent(this,'pause')
};

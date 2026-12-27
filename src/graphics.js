// Display list for the 2D subset. SVG and canvas share the pixbuf backend.
function xml(s){
 return String(s).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;')
}
function svgAttrs(attrs){
 return Object.entries(attrs).filter(([k])=>/^[a-zA-Z_][\w:.-]*$/.test(k))
   .map(([k,v])=>' '+k+'="'+xml(v)+'"').join('')
}
function graphic(node){
 const svg=node.tag==='svg';
 const w=svg?node.attrs.width||24:node.width,h=svg?node.attrs.height||24:node.height;
 const attrs=svg?{...node.attrs}:{width:w,height:h,viewBox:'0 0 '+w+' '+h};
 attrs.xmlns='http://www.w3.org/2000/svg';
 attrs['xmlns:xlink']='http://www.w3.org/1999/xlink';
 if(svg && !attrs.viewBox)attrs.viewBox=attrs.viewbox||'0 0 '+(parseFloat(w)||24)+' '+(parseFloat(h)||24);
 const body=svg?node.innerHTML:node.context?.list.join('')||'';
 return '<svg'+svgAttrs(attrs)+'>'+body+'</svg>'
}
class Context2D{
 constructor(canvas){
  this.canvas=canvas;this.list=[];this.stack=[];this.path='';
  this.fillStyle=this.strokeStyle='#000';this.lineWidth=1;this.globalAlpha=1;this.font='10px sans-serif'
 }
 save(){if(this.stack.length<32)this.stack.push([this.fillStyle,this.strokeStyle,this.lineWidth,this.globalAlpha,this.font])}
 restore(){if(this.stack.length)[this.fillStyle,this.strokeStyle,this.lineWidth,this.globalAlpha,this.font]=this.stack.pop()}
 draw(tag,attrs,stroke=false,text=''){
  if(this.list.length>=2048)return;
  attrs.opacity=this.globalAlpha;
  attrs.fill=stroke?'none':this.fillStyle;
  if(stroke){attrs.stroke=this.strokeStyle;attrs['stroke-width']=this.lineWidth}
  this.list.push('<'+tag+svgAttrs(attrs)+'>'+xml(text)+'</'+tag+'>')
 }
 fillRect(x,y,width,height){this.draw('rect',{x,y,width,height})}
 strokeRect(x,y,width,height){this.draw('rect',{x,y,width,height},true)}
 clearRect(x,y,w,h){
  if(x<=0&&y<=0&&x+w>=this.canvas.width&&y+h>=this.canvas.height){this.list=[];return}
  if(!this.list.length||this.list.length>=2048)return;
  const id='clear'+this.list.length;
  this.list.unshift('<mask id="'+id+'"><rect width="100%" height="100%" fill="white"/><rect'+svgAttrs({x,y,width:w,height:h,fill:'black'})+'/></mask><g mask="url(#'+id+')">');
  this.list.push('</g>')
 }
 beginPath(){this.path=''}
 closePath(){this.path+='Z'}
 moveTo(x,y){this.path+='M'+x+' '+y}
 lineTo(x,y){if(!this.path)this.moveTo(x,y);else this.path+='L'+x+' '+y}
 rect(x,y,w,h){this.moveTo(x,y);this.path+='h'+w+'v'+h+'h'+(-w)+'Z'}
 arc(x,y,r,start,end,ccw=false){
  const turn=2*Math.PI,delta=ccw?start-end:end-start;
  const span=delta>=turn?turn:((delta%turn)+turn)%turn;
  this.lineTo(x+r*Math.cos(start),y+r*Math.sin(start));
  for(let i=1;i<=2;i++){
   const a=start+(ccw?-1:1)*span*i/2;
   this.path+='A'+[r,r,0,0,ccw?0:1,x+r*Math.cos(a),y+r*Math.sin(a)].join(' ')
  }
 }
 fill(){this.draw('path',{d:this.path})}
 stroke(){this.draw('path',{d:this.path},true)}
 fillText(text,x,y){this.draw('text',{x,y,style:'font:'+this.font},false,text)}
 strokeText(text,x,y){this.draw('text',{x,y,style:'font:'+this.font},true,text)}
}
HTMLCanvasElement.prototype.getContext=function(type){
 if(this.tag!=='canvas'||type!=='2d')return null;
 return this.context??=new Context2D(this)
};
for(const [k,d] of [['width',300],['height',150]])Object.defineProperty(Element.prototype,k,{
 get(){return Number(this.attrs[k])||(this.tag==='canvas'?d:0)},
 set(v){this.attrs[k]=String(v);if(this.context)Object.assign(this.context,new Context2D(this))}
});

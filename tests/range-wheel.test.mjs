import {test} from 'node:test';
import assert from 'node:assert/strict';
import {wheelValue,mountRangeWheel} from '../web/range-wheel.mjs';

test('wheel increments preserve precision and clamp without changing the drag step',()=>{
 assert.equal(wheelValue(1.15,1,.1,.8,1.5),1.25);
 assert.equal(wheelValue(1.18,-1,.01,.8,2),1.17);
 assert.equal(wheelValue(.6,-1,.1,.5,30),.5);
 assert.equal(wheelValue(149,1,1,1,150),150);
 assert.equal(wheelValue(150,1,1,1,150),150);
 assert.equal(wheelValue(0,-1,1,0,100),0);
 assert.equal(wheelValue(-1,1,1,-32768,32768),0);
 let n=1.1;for(let i=0;i<100;i++)n=wheelValue(n,1,.01,0,10);
 assert.equal(n,2.1);
});

class Slider extends EventTarget {
 constructor(id,value,min,max){super();Object.assign(this,{id,valueAsNumber:value,min:String(min),max:String(max),disabled:false});}
}
const wheel=(target,deltaY,flags={})=>{
 const event=new Event('wheel',{cancelable:true});
 Object.assign(event,{deltaY,...flags});target.dispatchEvent(event);return event;
};

test('normal and smart sliders apply the specified steps exactly once and emit input/change',()=>{
 for(const prefix of ['', 'smart-']){
  const cases=[['caption-row-gap',3,1,0,100],['caption-outline-width',6.2,1,0,24],
   ['letter-spacing',1.15,.1,.8,1.5],['line-height',1.18,.01,.8,2],['hold',4,.1,.5,30],
   ['caption-previous-size',80,1,1,150],['caption-current-size',100,1,1,150]];
  for(const [id,start,step,min,max]of cases){
   const slider=new Slider(prefix+id,start,min,max);let inputs=0,changes=0;
   slider.addEventListener('input',()=>inputs++);slider.addEventListener('change',()=>changes++);
   mountRangeWheel({querySelectorAll:()=>[slider]});
   assert.equal(wheel(slider,-120).defaultPrevented,true);
   assert.equal(slider.valueAsNumber,Number((start+step).toFixed(6)),prefix+id);
   assert.equal(inputs,1);assert.equal(changes,1);
   wheel(slider,120);assert.equal(slider.valueAsNumber,start);
   const count=inputs;
   assert.equal(wheel(slider,-120,{ctrlKey:true}).defaultPrevented,false);
   assert.equal(wheel(slider,-120,{metaKey:true}).defaultPrevented,false);
   slider.disabled=true;assert.equal(wheel(slider,-120).defaultPrevented,false);
   assert.equal(inputs,count);assert.equal(slider.valueAsNumber,start);
  }
 }
});

test('offset wheels change only signed pixels while percentage drag values remain intact',()=>{
 for(const prefix of ['', 'smart-'])for(const role of ['history','current']){
  const slider=new Slider(`${prefix}caption-${role}-position`,12,-100,100);
  const pixels=new Slider(`${prefix}caption-${role}-offset-px`,-2,-32768,32768);
  let inputs=0;pixels.addEventListener('input',()=>inputs++);
  mountRangeWheel({querySelectorAll:()=>[slider],querySelector:selector=>{
   assert.equal(selector,`#${pixels.id}`);return pixels;
  }});
  wheel(slider,-120);assert.equal(pixels.valueAsNumber,-1);assert.equal(slider.valueAsNumber,12);
  wheel(slider,120);assert.equal(pixels.valueAsNumber,-2);assert.equal(inputs,2);
  pixels.valueAsNumber=32768;wheel(slider,-120);assert.equal(pixels.valueAsNumber,32768);assert.equal(inputs,2);
 }
});

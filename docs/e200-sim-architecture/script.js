'use strict';
const $ = id => document.getElementById(id);
function updateResolution(){
  const a=document.querySelector('input[name="mcu"]:checked').value;
  const b=document.querySelector('input[name="external"]:checked').value;
  const p=$('pull').value;
  const active=[a,b].filter(v=>v!=='High-Z');
  const conflict=active.includes('High')&&active.includes('Low');
  const result=conflict?'Unknown':active.length?active[0]:p==='Pull-up'?'High':p==='Pull-down'?'Low':'High-Z';
  const color=v=>v==='High'?'#16a34a':v==='Low'?'#2563eb':v==='Unknown'?'#dc2626':'#94a3b8';
  for(const [name,v] of [['mcu',a],['external',b],['net',result]]){
    $(name+'-val').textContent=v;$(name+'-val').setAttribute('fill',color(v));
    $(name+'-wire').setAttribute('stroke',color(v));$(name+'-wire').setAttribute('stroke-dasharray',v==='High-Z'?'6 4':'none');
  }
  $('net-dot').setAttribute('fill',color(result));
  $('net-message').textContent=conflict?'Electrical contention detected':active.length?'The active driver determines the net state.':p==='None'?'The net is floating.':'The weak pull determines the undriven net state.';
  $('net-message').style.color=conflict?'#b91c1c':'';
}
$('resolution-demo').addEventListener('change',updateResolution);updateResolution();
function updateClock(){const f=Number($('freq').value),n=Number($('interval').value);$('freq-value').textContent=f+' MHz';$('interval-value').textContent=(n/1000).toFixed(2)+' µs';$('period').textContent=(1000/f).toFixed(3)+' ns';$('cycles').textContent=Math.floor(n*f/1000).toLocaleString('en-US');}
$('freq').addEventListener('input',updateClock);$('interval').addEventListener('input',updateClock);updateClock();
const sidebar=$('sidebar'), menu=$('menu');menu.addEventListener('click',()=>{const open=sidebar.classList.toggle('open');menu.setAttribute('aria-expanded',String(open));});
const links=[...sidebar.querySelectorAll('a')];links.forEach(a=>a.addEventListener('click',()=>{sidebar.classList.remove('open');menu.setAttribute('aria-expanded','false');}));
function syncNav(){let selected=links[0];for(const a of links){const h=document.getElementById(a.hash.slice(1));if(h&&h.getBoundingClientRect().top<=120)selected=a;else break;}for(const a of links){a.classList.toggle('current',a===selected);if(a===selected)a.setAttribute('aria-current','location');else a.removeAttribute('aria-current');}}
window.addEventListener('scroll',syncNav,{passive:true});syncNav();

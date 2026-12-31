from pathlib import Path
from html import escape
import re
import mistune
from bs4 import BeautifulSoup
P=Path(__file__).parent
D={}
colors={'blue':'#2563eb','teal':'#0d9488','amber':'#d97706','purple':'#7c3aed','gray':'#64748b'}
def rect(x,y,w,h,lines, c='gray',fs=15):
    c=colors.get(c,c); lines=lines.split('|') if isinstance(lines,str) else lines
    start=y+h/2-(len(lines)-1)*9+5
    return f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="7" fill="{c}" fill-opacity=".09" stroke="{c}" stroke-width="1.4"/>'+''.join(f'<text x="{x+w/2}" y="{start+i*18}" font-size="{fs if i==0 else fs-2}" font-weight="{650 if i==0 else 400}" text-anchor="middle">{escape(s)}</text>' for i,s in enumerate(lines))
def line(path,c='gray',arrow=False,dash=False):
    return f'<path d="{path}" fill="none" stroke="{colors.get(c,c)}" stroke-width="1.7"'+(' marker-end="url(#arr)"' if arrow else '')+(' stroke-dasharray="5 4"' if dash else '')+'/>'
def tx(x,y,s,fs=13,anchor='middle',weight=400):return f'<text x="{x}" y="{y}" font-size="{fs}" text-anchor="{anchor}" font-weight="{weight}">{escape(s)}</text>'
def svg(key,title,w,h,body,caption=''):
    s=f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" role="img" aria-label="{escape(title)}"><title>{escape(title)}</title><defs><marker id="arr" markerWidth="7" markerHeight="7" refX="6" refY="3" orient="auto"><path d="M0 0 L6 3 L0 6" fill="#64748b"/></marker></defs><g font-family="system-ui, sans-serif" fill="#17263b">{body}</g></svg>'
    (P/'assets'/f'{key}.svg').write_text(s)
    D[key]=f'<figure class="diagram"><img src="assets/{key}.svg" alt="{escape(title)}"><figcaption>{escape(caption or title)}</figcaption></figure>'
# 1
b=rect(70,12,560,64,'SIL test environment|Python · Rust · Simulink · Browser')+line('M350 76 V98',arrow=True)+rect(70,98,560,65,'First-class pad harness|Stimulus · Capture · Wiring · Fault injection','teal')+line('M350 163 V190')
for i in range(16): b+=f'<rect x="{43+i*39}" y="190" width="24" height="16" rx="2" fill="#0d9488" fill-opacity=".45" stroke="#0d9488"/>'
b+='<rect x="28" y="206" width="644" height="360" rx="12" fill="#64748b" fill-opacity=".035" stroke="#64748b" stroke-width="1.5"/>'+rect(48,223,604,62,'Pad cells / SIUL / SIUL2|Mux · Input enable · Pulls · Output drivers','teal')
for i,n in enumerate(['GPIO','FlexPWM','FlexCAN','ADC','LINFlex','eTimer']): b+=rect(48+(i%3)*204,304+(i//3)*49,196,40,n,'amber')
for x in [146,350,554]: b+=line(f'M{x} 285 V304')+line(f'M{x} 344 V353')+line(f'M{x} 393 V410')
b+=rect(48,410,604,40,'Memory-mapped bus / INTC / clocks')
for i,(n,c) in enumerate([('e200 core 0|ISA interpreter','blue'),('e200 core N|ISA interpreter','blue'),('Flash / RAM|ECC / protection','blue')]): b+=line(f'M{146+i*204} 450 V466')+rect(48+i*204,466,196,65,n,c)
b+=tx(350,553,'Virtual microcontroller',15,weight=650)+line('M350 566 V587',arrow=True)+rect(28,587,644,65,'Deterministic simulation kernel|Virtual time · Events · Scheduling · Replay','purple')
for i,n in enumerate(['Linux','Windows','macOS','WASM']): b+=rect(28+162*i,670,158,35,n)
svg('architecture','High-level architecture',700,718,b)
# 2
b=''
for i,n in enumerate(['add','e_add16i','se_add']):
    x=20+i*192;b+=rect(x,12,176,48,n,'blue')+line(f'M{x+88} 60 V82 H300 V102')
b+=rect(110,102,380,61,'Shared arithmetic primitives|Result · Carry · Overflow','teal')+line('M300 163 V190',arrow=True)+rect(90,190,420,60,'Architectural state update|GPR · CR · XER · PC')
svg('arithmetic','Shared instruction execution primitives',600,262,b)
# 3
stages=[('Fetch','Read instruction through the guest memory interface'),('Decode','Determine encoding, instruction width and operands'),('Validate','Check core profile, privilege and instruction legality'),('Execute','Apply architectural instruction semantics'),('Commit','Apply instruction-specific state changes and side effects'),('Advance','Account for modeled execution time and process due events'),('Interrupt','Evaluate pending exceptions and interrupt delivery')]
b=''
for i,(a,z) in enumerate(stages):
    y=10+i*78;b+=rect(50,y,540,59,a+'|'+z,'blue' if i<4 else 'teal')+rect(10,y+12,31,31,str(i+1))
    if i<6:b+=line(f'M320 {y+59} V{y+78}',arrow=True)
svg('pipeline','Instruction execution pipeline',640,550,b)
# 4
b=''
for i,n in enumerate(['GPIO output','FlexPWM','Peripheral TX']):
    x=10+i*198;b+=rect(x,12,184,46,n,'blue')+line(f'M{x+92} 58 V74 L300 95')
b+='<path d="M160 95 H440 L392 140 H208 Z" fill="#d97706" fill-opacity=".11" stroke="#d97706" stroke-width="1.5"/>'+tx(300,123,'Output multiplexer',15,weight=650)+line('M300 140 V160',arrow=True)+rect(155,160,290,65,'Physical pad cell|Driver · Pulls · Input buffer','teal')+line('M445 190 H556 V115','teal',True)+tx(555,102,'Input mux',13)+line('M300 225 V247',arrow=True)+rect(205,247,190,43,'Package pin')+line('M300 290 V312',arrow=True)+rect(205,312,190,43,'DEVKIT header')+line('M300 355 V381 M65 381 H535','teal')+'<circle cx="300" cy="381" r="5" fill="#0d9488"/>'+tx(300,402,'External simulated electrical net')
svg('pad','Signal path from GPIO/peripherals through the physical pad to the external net',600,415,b)
# 5 dynamic resolution
D['resolution']='''<figure class="interactive" id="resolution-demo"><h4>Interactive pad resolution model</h4><div class="control-grid"><fieldset><legend>MCU output driver</legend><label><input type="radio" name="mcu" value="High" checked> High</label><label><input type="radio" name="mcu" value="Low"> Low</label><label><input type="radio" name="mcu" value="High-Z"> High impedance</label></fieldset><fieldset><legend>External test driver</legend><label><input type="radio" name="external" value="High"> High</label><label><input type="radio" name="external" value="Low"> Low</label><label><input type="radio" name="external" value="High-Z" checked> High impedance</label></fieldset></div><label class="select-label">Net pull resistor <select id="pull"><option>None</option><option selected>Pull-up</option><option>Pull-down</option></select></label><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 250" role="img" aria-label="Interactive resolved pad net"><g font-family="system-ui" fill="#17263b" text-anchor="middle"><rect x="20" y="15" width="235" height="76" rx="7" fill="#f1f5f9" stroke="#64748b"/><rect x="345" y="15" width="235" height="76" rx="7" fill="#f1f5f9" stroke="#64748b"/><text x="137" y="43" font-size="15">MCU pad</text><text x="462" y="43" font-size="15">Test harness</text><text id="mcu-val" x="137" y="70" font-size="21" font-weight="700">High</text><text id="external-val" x="462" y="70" font-size="21" font-weight="700">High-Z</text><path id="mcu-wire" d="M137 91 V130 H300" fill="none" stroke-width="3"/><path id="external-wire" d="M462 91 V130 H300" fill="none" stroke-width="3"/><path id="net-wire" d="M300 130 V170" fill="none" stroke-width="4"/><circle id="net-dot" cx="300" cy="130" r="6"/><rect x="175" y="170" width="250" height="66" rx="7" fill="#f1f5f9" stroke="#64748b"/><text x="300" y="193" font-size="15">Resolved net state</text><text id="net-val" x="300" y="220" font-size="22" font-weight="700">High</text></g></svg><figcaption id="net-message" aria-live="polite">The active driver determines the net state.</figcaption></figure>'''
# 6 clock
D['clock']='''<figure class="interactive" id="clock-demo"><h4>Virtual clock example</h4><label class="slider-label" for="freq">MCU clock frequency <output id="freq-value">200 MHz</output></label><input type="range" id="freq" min="20" max="300" step="20" value="200"><div class="range-labels"><span>20 MHz</span><span>160</span><span>300 MHz</span></div><label class="slider-label" for="interval">Simulated interval <output id="interval-value">1.00 µs</output></label><input type="range" id="interval" min="100" max="10000" step="100" value="1000"><div class="control-grid clock-results"><div>Clock period<strong id="period">5.000 ns</strong></div><div>Elapsed clock cycles<strong id="cycles">200</strong></div></div></figure>'''
# 7 ECU
b=''
for i,n in enumerate(['MPC5744P','MPC5744P','MPC5748G']):
    x=10+200*i;b+=f'<rect x="{x}" y="10" width="186" height="114" rx="9" fill="#2563eb" fill-opacity=".06" stroke="#2563eb"/>'+tx(x+93,34,f'ECU {i}',17,weight=650)+tx(x+93,56,n,14)+rect(x+16,72,154,38,'Firmware ELF')+line(f'M{x+93} 124 V143')+rect(x+10,143,166,38,'CAN transceiver','teal')+line(f'M{x+93} 181 V214','teal')+f'<circle cx="{x+93}" cy="214" r="4" fill="#0d9488"/>'
b+=line('M10 214 H596 M10 222 H596','teal')+tx(303,243,'Simulated CAN network',14)+line('M103 222 V266 M503 222 V266')+rect(10,266,186,61,'Plant model|Sensors / actuators','amber')+rect(410,266,186,61,'Virtual analyzer|CAN / GPIO / PWM','amber')+rect(10,347,586,40,'One shared deterministic simulation clock','purple')
svg('multi_ecu','Multiple virtual ECUs sharing a simulated CAN network and clock',606,400,b)
# 8 capture
b=''
for i in range(9):b+=f'<line x1="{110+i*60}" x2="{110+i*60}" y1="40" y2="275" stroke="#64748b" opacity=".18"/>'
b+='<rect x="350" y="40" width="50" height="235" fill="#d97706" fill-opacity=".09"/>'
for y,n in [(80,'FAULT'),(160,'PWM'),(240,'SHUTDOWN')]:b+=tx(8,y,n,14,'start',600)
b+=line('M110 60 H350 V100 H590','blue')+line('M110 180 V140 H134 V180 H170 V140 H194 V180 H230 V140 H254 V180 H290 V140 H314 V180 H350 V140 H374 V180 H590','teal')+line('M110 260 H374 V220 H590','purple')+line('M350 28 V275 M374 105 V275','amber',dash=True)+line('M350 274 V285 H400 V274','amber')+tx(350,20,'Fault injected',13)+tx(375,301,'Deadline',13)+tx(110,328,'Before fault',13,'start')+tx(590,328,'After fault',13,'end')
svg('capture','Expected PWM fault shutdown capture',610,340,b,'Conceptual, not-to-scale timing capture of a PWM shutdown test.')
# 9 studio mockup html
D['studio']='''<figure class="studio"><div class="studio-title"><strong>▣ e200 Studio</strong><span>UI concept</span></div><div class="studio-toolbar"><span>▶ Run</span><span>Ⅱ Pause</span><span>▸ Step</span><span>↺ Reset</span><b>MPC5744P</b></div><div class="studio-grid"><div class="panel"><h4>Core registers</h4><dl><dt>PC</dt><dd>01000420</dd><dt>LR</dt><dd>010003AC</dd><dt>MSR</dt><dd>00008000</dd><dt>R0</dt><dd>00000000</dd><dt>R1</dt><dd>40007FC0</dd><dt>R3</dt><dd>00000001</dd></dl></div><div class="panel"><h4>Disassembly</h4><div class="asm">se_li r3, 1<br>e_lis r4, 0x4000<br><mark>se_stw r3, 0(r4)</mark><br>se_addi r3, 1<br>se_b .Lloop</div></div><div class="panel"><h4>Virtual MCU</h4><img src="assets/studio-chip.svg" alt="Virtual e200z4 microcontroller"></div><div class="panel"><h4>Virtual bench</h4><div class="led-row">RGB LED <span><i class="red"></i><i class="green"></i><i></i></span></div><p>Potentiometer: 2.50 V</p><div class="pot"><i></i></div><dl><dt>SW1</dt><dd>Released</dd><dt>SW2</dt><dd>Released</dd><dt>CAN0</dt><dd class="active">Active</dd></dl></div></div><div class="panel"><h4>Logic analyzer</h4><img src="assets/studio-trace.svg" alt="Logic analyzer showing GPIO0, GPIO1, PWM0 and CAN TX waveforms"></div><figcaption>Conceptual browser laboratory interface (not an implemented emulator).</figcaption></figure>'''
b=''
for i in range(10):
    for x,active in [(15,i in [2,5]),(190,i==3)]: b+=f'<rect x="{x}" y="{18+i*13}" width="36" height="8" rx="1" fill="{"#16a34a" if active else "#94a3b8"}"/>'
b+=rect(51,8,139,148,'e200z4|MPC5744P')+'<circle cx="62" cy="20" r="4" fill="#64748b"/>'
svg('studio-chip','Virtual MCU',240,164,b)
b=''
for i in range(9):b+=f'<line x1="{85+i*62}" x2="{85+i*62}" y1="4" y2="158" stroke="#64748b" opacity=".15"/>'
for i,(n,p,c) in enumerate([('GPIO0','M85 30 H155 V10 H320 V30 H450 V10 H581','blue'),('GPIO1','M85 50 H240 V70 H405 V50 H581','purple'),('PWM0','M85 110 V90 H110 V110 H145 V90 H170 V110 H205 V90 H230 V110 H265 V90 H290 V110 H325 V90 H350 V110 H385 V90 H410 V110 H445 V90 H470 V110 H505 V90 H530 V110 H565 V90 H581','teal'),('CAN_TX','M85 130 H215 V150 H235 V130 H255 V150 H295 V130 H330 V150 H370 V130 H390 V150 H430 V130 H581','amber')]):b+=tx(4,24+i*40,n,13,'start')+line(p,c)
svg('studio-trace','Logic analyzer traces',600,164,b)
# 10 V-model
b=line('M34 32 L350 350 L666 32')
for i,(l,r) in enumerate([('System requirements','Hardware correlation'),('MCU requirements','System SIL tests'),('ISA / IP requirements','Integration tests'),('Detailed semantics','Unit tests')]):
    y=32+i*82;x=34+i*81.5;rx=666-i*81.5;b+=line(f'M{x} {y} H{rx}',dash=True)+f'<circle cx="{x}" cy="{y}" r="6" fill="#2563eb"/><circle cx="{rx}" cy="{y}" r="6" fill="#0d9488"/>'+tx(x+9,y-10,l,14,'start')+tx(rx-9,y+19,r,14,'end')
b+='<circle cx="350" cy="350" r="9" fill="#7c3aed"/>'+tx(350,380,'Rust implementation',16,weight=650)
svg('vmodel','V-model development and verification',700,395,b)
# 11 correlation
b=rect(210,10,280,46,'Identical ELF')+line('M350 56 V76 H177 V94 M350 76 H523 V94')+rect(25,94,304,68,'Physical DEVKIT|HIL execution','blue')+rect(371,94,304,68,'Virtual DEVKIT|SIL execution','teal')+line('M177 162 V185 M523 162 V185')+rect(25,185,304,68,'Physical logic analyzer|Hardware trace')+rect(371,185,304,68,'Virtual logic analyzer|Simulation trace')+line('M177 253 V273 H350 V293 M523 253 V273 H350')+rect(125,293,450,52,'Waveform comparison / tolerance','purple')
svg('correlation','Hardware correlation using identical firmware and physical/virtual logic analyzers',700,358,b)
# 12 roadmap
phases=[('Specifications','ISA inventory, core profiles, requirements, reference manuals'),('Instruction engine','VLE decoder, CPU state, integer arithmetic, branches, loads/stores'),('Simulation foundation','Virtual time, event queue, pads, nets and waveform capture'),('MPC5744P boot','Memory map, reset, startup code, clock configuration and interrupts'),('First pin-level SIL','SIUL2, GPIO, virtual LEDs, switches and wiring assertions'),('FreeRTOS','Exception handling, system timers, context switching and scheduling'),('Control peripherals','FlexPWM, ADC, eTimer, FlexCAN and XCP'),('WASM laboratory','Browser execution, virtual bench, debugger and logic analyzer'),('Multicore','MPC5748G, shared memory, inter-core synchronization'),('ISA expansion','Remaining e200 profiles, SPE, SPE2, LSP and EFPU coverage')]
D['roadmap']='<figure class="roadmap"><ol>'+''.join(f'<li><span class="phase-num">{i:02}</span><div><small>Phase {i}</small><strong>{escape(t)}</strong><p>{escape(d)}</p></div></li>' for i,(t,d) in enumerate(phases))+'</ol><figcaption>Implementation phases 0–9</figcaption></figure>'
# 13 ecosystem
b=rect(95,10,510,60,'LLVM PowerPC e200 EABI|Compiler / assembler / linker','blue')+line('M350 70 V90',arrow=True)+rect(210,90,280,40,'Firmware ELF')+line('M350 130 V150',arrow=True)+rect(95,150,510,70,'e200-sim|CPU · MCU · Pads · Virtual time','teal')
for i,(n,s) in enumerate([('Periscope','Debugging'),('XCP Client','Measurement'),('SIL Harness','Verification')]):
    x=10+i*230;b+=line(f'M350 220 V245 H{x+110} V265',arrow=True)+rect(x,265,220,60,n+'|'+s)
svg('ecosystem','Unified embedded development ecosystem',700,338,b)
# render
raw=(P/'proposal.md').read_text()
md=mistune.create_markdown(plugins=['table'],escape=False)
body=md(raw)
for k,v in D.items(): body=body.replace('<p>{{'+k+'}}</p>',v)
soup=BeautifulSoup(body,'html.parser')
nav=[]
for h in soup.find_all(['h2','h3']):
    t=h.get_text(); slug=re.sub(r'[^a-z0-9]+','-',t.lower()).strip('-'); h['id']=slug
    if h.name=='h2':nav.append((slug,t))
# group top level sections
out=[]; current=[]
for el in list(soup.children):
    if getattr(el,'name',None)=='h2':
        if current:out.append(''.join(map(str,current)))
        current=[el]
    else:current.append(el)
if current:out.append(''.join(map(str,current)))
sections=''.join(f'<section class="{"intro" if i==0 else "chapter"}">{s}</section>' for i,s in enumerate(out))
navhtml=''.join(f'<a href="#{slug}">{escape(t)}</a>' for slug,t in nav)
html=f'''<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>e200-RS | Pin-centric e200 simulation architecture</title><link rel="stylesheet" href="style.css"><script src="script.js" defer></script></head><body><header class="topbar"><a href="#top" class="brand"><span class="brand-icon">e200</span><span>e200-sim<small>Architecture proposal</small></span></a><nav class="toplinks" aria-label="Primary navigation"><a href="#1-high-level-architecture">Architecture</a><a href="#5-first-class-pad-harness">Pad harness</a><a href="#9-sil-test-scenario-language">SIL</a><a href="#13-verification-and-validation">Verification</a><a href="#15-implementation-roadmap">Roadmap</a></nav><button id="menu" aria-controls="sidebar" aria-expanded="false">Contents</button></header><div class="layout" id="top"><aside id="sidebar"><div class="nav-label">CONTENTS <span>19 SECTIONS</span></div><nav aria-label="Section navigation">{navhtml}</nav></aside><main><div class="eyebrow">ENGINEERING DESIGN PROPOSAL <span> / </span> RUST · POWER ARCHITECTURE · SIL</div>{sections}<footer>e200-sim architecture proposal · Offline HTML edition</footer></main></div></body></html>'''
(P/'index.html').write_text(html)
assert len(nav)==19
assert '{{' not in html, 'missing diagram'
print('sections',len(nav),'tables',len(soup.find_all('table')),'code blocks',len(soup.find_all('pre')),'visuals',len(D)-2,'assets',len(list((P/'assets').glob('*.svg'))))

"""Render the six concept plates as PNGs. Not a browser or r9 guest screenshot.
Requires Pillow and DejaVu Sans Mono. The standalone HTML retains the original UI mockups.
"""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).parent
W,H=1120,640
PAPER='#f9f6e8'; DESK='#c5cebd'; INK='#263630'; LINE='#839184'; TAG='#e1e7c3'; BLUE='#d9e6eb'; FOCUS='#b9d4c3'; DARK='#263831'; WHITE='#fffdf4'; GREEN='#387344'; RED='#ab503b'; GOLD='#efcc80'
FONT='/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf'
BOLD='/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf'
def text(x,y,s,color=INK,size=17,bold=False):
    d.text((x,y),s,font=ImageFont.truetype(BOLD if bold else FONT,size),fill=color)
def rect(x,y,w,h,fill=PAPER,outline=LINE,width=1):
    d.rectangle((x,y,x+w,y+h),fill=fill,outline=outline,width=width)
def lines(x,y,ss,color=INK,size=17,step=28):
    for i,s in enumerate(ss):
        if isinstance(s,tuple): text(x,y+i*step,s[0],s[1],size)
        else: text(x,y+i*step,s,color,size)
def start(mode,active,menus='File  Edit  Plumb  Window'):
    global im,d
    im=Image.new('RGB',(W,H),DESK);d=ImageDraw.Draw(im)
    rect(0,0,W-1,40,PAPER); text(13,7,'9space',INK,22,True);text(130,11,menus,size=16);text(920,11,active+'  09:41',size=15)
    rect(0,40,W-1,40,'#e2e8d7'); text(14,51,'r9 / rio-port',size=17,bold=True);text(279,52,'Desktop',size=15)
    for i,m in enumerate(['Tile','Canvas','Spatial']):
        x=800+i*95
        if m==mode: rect(x,46,89,27,DARK,DARK);text(x+10,50,m,'#e3eddc',15)
        else:text(x+10,50,m,size=15)
    rect(0,H-34,W-1,33,PAPER);text(14,H-26,'●  local workspace  /mnt/wsys',GREEN,14);text(831,H-26,'JetStream / 9P',size=14)
def win(x,y,w,h,title,ops='',fill=PAPER,header=TAG,focus=False,tag=None):
    rect(x+3,y+3,w,h,'#a4b49e','#a4b49e')
    rect(x,y,w,h,fill,'#4c725d' if focus else LINE,3 if focus else 1)
    rect(x,y,w,33,header);rect(x+9,y+10,12,12,PAPER,LINE)
    text(x+30,y+7,title,size=17,bold=True)
    if ops:
        t=ImageFont.truetype(FONT,13);ow=d.textlength(ops,font=t)
        text(x+w-10-ow,y+10,ops,size=13)
    if tag: rect(x,y+33,w,27,'#e9ecd6');text(x+9,y+39,tag,size=13)
    return x+12,y+(69 if tag else 45)
def save(n): im.save(ROOT/n,optimize=True)
def browser(x,y,w,h,clipped=True):
    a,b=win(x,y,w,h,'ladybird','Back Reload',WHITE,BLUE,True)
    rect(a,b,w-24,28,'#e9ecd6');text(a+7,b+5,'‹  ›  ↻  r9.test',size=15)
    text(a+10,b+43,'r9 / docs / source',size=15)
    d.line((a+10,b+65,x+w-20,b+65),fill=LINE)
    text(a+10,b+80,'Window test',size=25,bold=True);text(a+10,b+120,'Native graphics in Rust.',size=16)
    rect(a+10,b+160,140 if clipped else 220,37,'#d2e4b7','#879c71')
    text(a+20,b+169,'Open worksp...' if clipped else 'Open workspace',size=16)
    if h>330: text(a+10,b+213,'The action label is clipped.' if clipped else 'Label fits.',RED if clipped else GREEN,14)
    rect(x,y+h-30,w,30,'#e2e8d7');text(x+10,y+h-23,'● Ladybird   ○ rc      Swap',size=13)
def tree(x,y,w,h,items):
    a,b=win(x,y,w,h,'r9','Open Info')
    for i,s in enumerate(items):
        if 'layout.rs' in s or 'style.css' in s: rect(a-5,b+i*27,w-14,25,'#d5e4b7','#d5e4b7')
        text(a,b+i*27,s,size=16)
def arrow(x1,y1,x2,y2):
    d.line((x1,y1,x2,y2),fill='#4b7259',width=4)
    d.polygon([(x2,y2),(x2-10,y2-7),(x2-10,y2+7)],fill='#4b7259')
def node(x,y,w,h,title,body,ports,header=TAG):
    a,b=win(x,y,w,h,title,header=header)
    lines(a,b,body,size=15,step=25)
    rect(x,y+h-29,w,29,'#e9ecd6');d.ellipse((x+8,y+h-21,x+20,y+h-9),fill=GOLD,outline=LINE);text(x+27,y+h-23,ports,size=13)
start('Spatial','sevki','File  View  Go  Window')
for j,label in enumerate(['r9','home','build@pi','Trash']):
    y=111+j*102;rect(30,y,58,43,PAPER);text(45,y+9,'▰',size=21);text(16,y+48,label,size=15)
a,b=win(135,111,470,420,'/usr/sevki','Info View',focus=True,tag='4 folders · 1 selected')
for i,label in enumerate(['r9','notes','src','artifacts']):
    x=a+20+(i%2)*205;y=b+25+(i//2)*135
    if i==0:rect(x-10,y-10,160,105,'#dce6c0')
    rect(x+20,y,74,49,'#f0d89e','#a48d5a');rect(x+20,y-9,30,10,'#f0d89e','#a48d5a');text(x+16,y+63,label,size=19)
a,b=win(665,180,385,218,'Context menu')
for i,s in enumerate(['New workspace','Open in Acme','Open terminal here','Mount remote','Get Info']):
    if i==0: rect(a-5,b-3,355,29,FOCUS)
    text(a,b+i*30,s,size=17,bold=i==0)
save('01-spatial.png')
start('Tile','acme')
tree(12,92,218,496,['▾ user/','  ▾ rio/','    layout.rs','    window.rs','    event.rs','  ▸ acme/','  ▸ ladybird/','▸ port/','▸ tools/','  AGENTS.md'])
a,b=win(240,92,520,496,'acme','Newcol Kill',focus=True,tag='user/rio/layout.rs | Put Look Undo Redo')
for i,s in enumerate(['// Workspace layout','pub enum Layout {','    Tile,','    Canvas,','    Spatial,','}','','fn arrange(&mut self) {','    self.reflow();','}']):
    if i==7:rect(a-5,b+i*28,492,27,'#e2e6b6','#e2e6b6')
    text(a,b+i*28,f'{i+1:2}  {s}',size=17)
a,b=win(770,92,338,225,'+Errors');lines(a,b,['cargo xtask test',('ok geometry',GREEN),('ok clipping',GREEN),('ok focus',GREEN),'12 passed; 0 failed'],size=15,step=25)
a,b=win(770,327,338,261,'rc','Send Snarf',DARK);lines(a,b,['/usr/sevki/r9','% cargo xtask test',('12 passed','#a6d69f'),'% ladybird http://r9.test','▌'], '#e3eddc',15,27)
save('02-tile.png')
start('Tile','ladybird','File  History  Inspect  Window')
tree(12,92,205,496,['▾ user/','  ▸ rio/','  ▸ acme/','▾ fixtures/','  index.html','  style.css','▸ tools/','  Cargo.toml'])
a,b=win(227,92,446,496,'acme','Put Look',tag='fixtures/style.css | Put Look Undo')
for i,s in enumerate(['.toolbar {','  display: flex;','  gap: 8px;','}','','.action {','  width: 80px;','  overflow: hidden;','}']):
    if i==6:rect(a-5,b+i*28,416,27,'#e2e6b6','#e2e6b6')
    text(a,b+i*28,f'{i+1:2}  {s}',size=17)
browser(683,92,425,496)
save('03-browser.png')
start('Canvas','canvas','File  Workspace  Connect  Window')
for xx in range(10,W,18):
    for yy in range(89,570,18): d.point((xx,yy),fill='#91a38d')
xs=[13,391,769];ys=[103,342]
for x in [351,729]:
    arrow(x,200,x+37,200);arrow(x,439,x+37,439)
node(xs[0],ys[0],338,202,'acme',['style.css','Put',('saved',GREEN)],'out: file.saved')
node(xs[1],ys[0],338,202,'tests',[('12 passed',GREEN),'cargo xtask test'],'in: run   out: pass',BLUE)
node(xs[2],ys[0],338,202,'ladybird',['Window test','Rendered preview'],'in: reload')
node(xs[0],ys[1],338,202,'capture',['Window test',('Open worksp...',RED)],'out: image/png',BLUE)
node(xs[1],ys[1],338,202,'agent / Muse',['Fix clipped label.','Waiting for review'],'in: image   out: diff')
node(xs[2],ys[1],338,202,'review',[('- width: 80px',RED),('+ width: auto',GREEN)],'in: patch',BLUE)
rect(13,559,1094,36,'#f6e2b0');text(24,568,'acme.file.saved → tests.run   |   path   |   enabled   |   disconnect',size=16)
save('04-canvas.png')
start('Tile','review','File  Plumb  Review  Window')
a,b=win(12,92,429,218,'window capture','Snarf Save',WHITE,BLUE);text(a,b,'Window test',size=23,bold=True);rect(a,b+42,155,33,'#d2e4b7');text(a+8,b+49,'Open worksp...',RED,15);text(a,b+98,'frame-0042.png · window 42',size=15)
a,b=win(12,320,429,268,'Muse','Pause Inspect');lines(a,b,['Prompt:','Fix the clipped label.','Do not change the rest.','','Scope: fixtures/style.css','Attachment: frame-0042.png',('Patch ready for review',GREEN)],size=16,step=26)
a,b=win(451,92,657,496,'patch / Muse','Look Next',focus=True,tag='fixtures/style.css | 1 file | pending')
lines(a,b,['  .action {'],size=18)
rect(a,b+37,626,31,'#f5dcd0');text(a+5,b+43,'-   width: 80px;',RED,18)
rect(a,b+69,626,58,'#e0edcf');text(a+5,b+75,'+   width: auto;',GREEN,18);text(a+5,b+102,'+   min-width: 80px;',GREEN,18)
lines(a,b+142,['    overflow: hidden;','  }'],size=18)
for x,label,btn in [(a,'Before','Open worksp...'),(a+320,'After','Open workspace')]:
    rect(x,b+213,300,110,WHITE);text(x+10,b+224,label,size=15,bold=True);rect(x+10,b+255,155 if label=='Before' else 237,35,'#d2e4b7');text(x+18,b+264,btn,size=15)
rect(a,b+340,173,33,'#c5dfb4');text(a+10,b+348,'Apply patch',size=16,bold=True);text(a+193,b+348,'Reject  Open in Acme',size=16)
save('05-review.png')
start('Tile','framework','File  Sessions  Mount  Window')
a,b=win(12,92,300,496,'Sessions')
for i,(h,s) in enumerate([('framework','local'),('build@pi','online · rio-port'),('browser@mini','online · Ladybird')]):
    if i==1:rect(a-5,b+i*80-5,277,70,FOCUS)
    text(a,b+i*80,h,size=17,bold=True);text(a,b+i*80+28,s,size=14)
text(a,b+253,'● attached to rio-port',GREEN,15);text(a,b+295,'Detach  Import pane',size=14)
a,b=win(322,92,406,215,'Ladybird ↗ mini','Reload',WHITE,BLUE);text(a,b,'r9.test',size=15);text(a,b+38,'Window test',size=23,bold=True);rect(a,b+80,220,34,'#d2e4b7');text(a+9,b+87,'Open workspace',size=16)
a,b=win(322,317,406,271,'rc ↗ pi','Send Snarf',DARK);lines(a,b,['build@pi / r9','% cargo xtask test',('12 passed','#a6d69f'),'% ▌','session resumed'],'#e3eddc',16,27)
a,b=win(738,92,370,496,'acme','Put Look',focus=True,tag='fixtures/style.css')
lines(a,b,['.action {','  width: auto;','  min-width: 80px;','  overflow: hidden;','}','','local editor',('patch applied',GREEN)],size=16)
save('06-remote.png')

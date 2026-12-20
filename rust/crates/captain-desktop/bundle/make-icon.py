# Draws icon.png (1024 px, macOS icon grid: 824 px body, 185 px corners). Rerun after a change:
#   python3 make-icon.py   (needs Pillow; the PNG is checked in, so builds do not need Python)
import math
from PIL import Image, ImageDraw
S=4096  # draw big, downsample for smooth edges
img=Image.new("RGBA",(S,S),(0,0,0,0))
d=ImageDraw.Draw(img)
# macOS icon grid: 824/1024 body, centered
m=int(S*100/1024); r=int(S*185/1024)
# vertical gradient body
body=Image.new("RGBA",(S,S),(0,0,0,0))
bd=ImageDraw.Draw(body)
for y in range(m,S-m):
    t=(y-m)/(S-2*m)
    c=(int(32+(18-32)*t),int(46+(26-46)*t),int(78+(44-78)*t),255)
    bd.line([(m,y),(S-m,y)],fill=c)
mask=Image.new("L",(S,S),0)
ImageDraw.Draw(mask).rounded_rectangle([m,m,S-m,S-m],radius=r,fill=255)
img.paste(body,(0,0),mask)
cx=cy=S/2
W=(236,240,247,255)
A=(242,178,74,255)
R=S*0.25; ring=S*0.045
# spokes with handles
for k in range(8):
    a=math.pi/8+k*math.pi/4
    x1,y1=cx+math.cos(a)*S*0.07,cy+math.sin(a)*S*0.07
    x2,y2=cx+math.cos(a)*S*0.335,cy+math.sin(a)*S*0.335
    d.line([(x1,y1),(x2,y2)],fill=W,width=int(S*0.034))
    hr=S*0.03
    d.ellipse([x2-hr,y2-hr,x2+hr,y2+hr],fill=W)
d.ellipse([cx-R,cy-R,cx+R,cy+R],outline=W,width=int(ring))
hub=S*0.085
d.ellipse([cx-hub,cy-hub,cx+hub,cy+hub],fill=A)
hub2=S*0.035
d.ellipse([cx-hub2,cy-hub2,cx+hub2,cy+hub2],fill=(32,46,78,255))
import os
img.resize((1024, 1024), Image.LANCZOS).save(os.path.join(os.path.dirname(os.path.abspath(__file__)), "icon.png"), optimize=True)

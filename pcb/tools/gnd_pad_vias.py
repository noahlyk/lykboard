"""Add a GND via + stub next to the MCU GND pads the fan-out left unconnected (tools: python3 gnd_pad_vias.py IN OUT PAD...).
Uses the Ground-class via (0.5 / 0.25) and 0.15 mm stubs, clearance 0.135.  Run finalize.py afterwards (zone refill)."""
import pcbnew,sys,math
b=pcbnew.LoadBoard(sys.argv[1]); M=1e6
P=lambda x,y:pcbnew.VECTOR2I(int(x*M),int(y*M))
gnd=b.FindNet("GND").GetNetCode()
u=[f for f in b.GetFootprints() if f.GetReference()=="U300"][0]
others=[]
for t in b.GetTracks():
    if t.GetNetCode()!=gnd: others.append(t)
for f in b.GetFootprints():
    for p in f.Pads():
        if p.GetNetCode()!=gnd: others.append(p)
def free(shape,layers,clr=0.135):
    for o in others:
        cl=o.GetClass()
        for L in layers:
            if cl=="PCB_TRACK" and o.GetLayer()!=L: continue
            if cl!="PCB_TRACK" and not o.IsOnLayer(L): continue
            sh=o.GetEffectiveShape(L) if cl=="PAD" else o.GetEffectiveShape()
            if sh.Collide(shape,int(clr*M)): return False
    return True
for n in sys.argv[3:]:
    p=u.FindPadByNumber(n); c=p.GetPosition(); cx,cy=c.x/M,c.y/M
    done=False
    for r in [0.8+0.1*k for k in range(0,40)]:
        for a in range(0,360,15):
            vx,vy=cx+r*math.cos(math.radians(a)),cy+r*math.sin(math.radians(a))
            via=pcbnew.SHAPE_CIRCLE(P(vx,vy),int(0.25*M))
            seg=pcbnew.SHAPE_SEGMENT(P(cx,cy),P(vx,vy),int(0.15*M))
            if free(via,[pcbnew.F_Cu,pcbnew.B_Cu]) and free(seg,[pcbnew.B_Cu]):
                t=pcbnew.PCB_TRACK(b); t.SetStart(P(cx,cy)); t.SetEnd(P(vx,vy)); t.SetLayer(pcbnew.B_Cu); t.SetWidth(int(0.15*M)); t.SetNetCode(gnd); b.Add(t)
                v=pcbnew.PCB_VIA(b); v.SetPosition(P(vx,vy)); v.SetDrill(int(0.25*M)); v.SetWidth(int(0.5*M)); v.SetNetCode(gnd); v.SetViaType(pcbnew.VIATYPE_THROUGH); b.Add(v)
                print("pad",n,"via at",round(vx,2),round(vy,2)); done=True; break
        if done: break
    if not done: print("pad",n,"NO SPOT")
pcbnew.SaveBoard(sys.argv[2],b)

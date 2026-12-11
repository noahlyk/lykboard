#!/usr/bin/env python3
"""How tracks end and meet: the flaws a person sees when zooming in, which DRC does not (it only wants copper to touch).

    python3 tools/joints.py [--pcb kicad/steno.kicad_pcb] [--list [KIND]]

 * overlap  a track end joined only because two widths of copper overlap: not on another end, on the centre line of
            another track, on a via centre or inside a pad (reads as a broken line or a kink)
 * stickout an end wider than everything it meets, with nothing straight ahead: its round cap pokes out past the join
 * short    a segment under 0.3 mm that is not a chamfer (two 45 degree bends the same way) and not a direct hop
 * via      a track that ends in, bends in or crosses a via off its centre
 * pad      a track that enters a pad off centre and does not end under it within 0.2 mm of the centre (long pads: long axis)
USB_D* (the matched pair) is left out.  tools/check_routing.py limits the counts (pcb/quality_limits.json)."""
import argparse
import collections
import math
import os

import pcbnew

M=1e6
SHORT=0.3
def load(b):
    segs=[];vias=collections.defaultdict(list);pads=collections.defaultdict(list)
    for t in b.GetTracks():
        n=t.GetNetname()
        if t.GetClass()=="PCB_VIA": vias[n].append(((t.GetPosition().x,t.GetPosition().y),t.GetWidth(pcbnew.F_Cu)/2))
        else: segs.append((n,t.GetLayer(),(t.GetStart().x,t.GetStart().y),(t.GetEnd().x,t.GetEnd().y),t.GetWidth()))
    for f in b.GetFootprints():
        for p in f.Pads():
            if p.GetNetname(): pads[p.GetNetname()].append((f.GetReference(),p))
    return segs,vias,pads
def sd(p,a,c):
    dx,dy=c[0]-a[0],c[1]-a[1]; u=max(0,min(1,((p[0]-a[0])*dx+(p[1]-a[1])*dy)/(dx*dx+dy*dy or 1)))
    return math.hypot(p[0]-a[0]-u*dx,p[1]-a[1]-u*dy),u
def cs(p,q): return (p[0]*q[0]+p[1]*q[1])/((math.hypot(*p)*math.hypot(*q)) or 1)
def V(a,b): return (b[0]-a[0],b[1]-a[1])
def flaws(b):
    segs,vias,pads=load(b)
    ends=collections.defaultdict(list)    # (net,layer,point) -> [(i, other point)]
    for i,(n,l,a,c,w) in enumerate(segs):
        ends[n,l,a].append((i,c)); ends[n,l,c].append((i,a))
    grid=collections.defaultdict(set)
    for i,(n,l,a,c,w) in enumerate(segs):
        k=int(max(abs(c[0]-a[0]),abs(c[1]-a[1]))//5e5)+1
        for s in range(k+1):
            grid[n,l,(a[0]+(c[0]-a[0])*s//k)//1000000,(a[1]+(c[1]-a[1])*s//k)//1000000].add(i)
    def near(n,l,q):
        x,y=q[0]//1000000,q[1]//1000000
        return {i for dx in (-1,0,1) for dy in (-1,0,1) for i in grid.get((n,l,x+dx,y+dy),())}
    def on_line(n,l,q):
        return [j for j in near(n,l,q) if q not in segs[j][2:4] and sd(q,segs[j][2],segs[j][3])[0]<1500]
    def pad_at(n,l,q):
        v=pcbnew.VECTOR2I(int(q[0]),int(q[1]))
        return [(r,p) for r,p in pads[n] if p.IsOnLayer(l) and p.HitTest(v)]
    def via_at(n,q):
        return [v for v in vias[n] if math.dist(q,v[0])<v[1]]
    def arms(n,l,q):
        out=[(i,V(q,o),segs[i][4]) for i,o in ends[n,l,q]]
        for j in on_line(n,l,q):
            out+=[(j,V(q,segs[j][2]),segs[j][4]),(j,V(q,segs[j][3]),segs[j][4])]
        return out
    res=[]
    def add(kind,n,l,q,info=""):
        res.append((kind,n,b.GetLayerName(l),round(q[0]/M,3),round(q[1]/M,3),info))
    for (n,l,q),es in list(ends.items()):
        if n.startswith("USB_D"): continue
        ar=arms(n,l,q); pd=pad_at(n,l,q); vs=via_at(n,q)
        centre=any(math.dist(q,v[0])<2000 for v in vs)
        if len(ar)==1 and not pd and not vs:
            add("overlap",n,l,q,"end joins by overlap only"); continue
        if centre: continue
        # vertex inside a via but not at its centre: kinked / off-centre entry
        if vs and (len(ar)==1 or any(cs(ar[0][1],x[1])>-0.9999 for x in ar[1:])):
            add("via",n,l,q,"bend or end %.3f off the via centre"%(math.dist(q,vs[0][0])/M)); continue
        if pd or vs: continue
        # stick-out: an arm wider than all it meets, with nothing straight ahead behind it
        if len(ar)>1:
            for i,v,w in ar:
                rest=[x for x in ar if x[0]!=i or x[1]!=v]
                if w>max(x[2] for x in rest)+1000 and not any(cs(v,x[1])<-0.9999 for x in rest):
                    add("stickout",n,l,q,"%.2f mm end past a %.2f mm track"%(w/M,max(x[2] for x in rest)/M))
    # short segments
    for i,(n,l,a,c,w) in enumerate(segs):
        ln=math.dist(a,c)
        if ln>=SHORT*M or n.startswith("USB_D"): continue
        side=[]
        for q,o in ((a,c),(c,a)):
            ar=[x for x in arms(n,l,q) if x[0]!=i]
            if pad_at(n,l,q) or via_at(n,q) or len(ar)!=1: side.append("anchor"); continue
            d,e=V(q,o),ar[0][1]
            if cs(d,e)<-0.9999: side.append("straight")
            elif abs(cs(d,e)+0.7071)<0.02: side.append(d[0]*e[1]-d[1]*e[0]>0)
            else: side.append("bend")
        s,t=side
        if s=="anchor" and t=="anchor" or "straight" in side: continue
        if isinstance(s,bool) and isinstance(t,bool) and s!=t: continue      # a chamfer
        add("short",n,l,a,"%.3f mm segment (%s, %s)"%(ln/M,s,t))
    def chain_ends(n,l,q,p):
        """the ends of the track's pieces that stay under pad p, from q on"""
        seen, stack = {q}, [q]
        while stack:
            for j,o in ends[n,l,stack.pop()]:
                if o not in seen and p.HitTest(pcbnew.VECTOR2I(int(o[0]),int(o[1]))):
                    seen.add(o); stack.append(o)
        return seen
    # entries into pads and vias
    for i,(n,l,a,c,w) in enumerate(segs):
        if n.startswith("USB_D"): continue
        for v in vias[n]:
            ia,ic=math.dist(a,v[0])<v[1],math.dist(c,v[0])<v[1]
            d,u=sd(v[0],a,c)
            if ia!=ic or (not ia and d<v[1]-w/2 and 0<u<1):
                q,o=(a,c) if ia else (c,a)
                dx,dy=V(q,o)
                off=abs((v[0][0]-q[0])*dy-(v[0][1]-q[1])*dx)/math.hypot(dx,dy)
                if off>5000: add("via",n,l,q,"track passes %.3f off the via centre"%(off/M))
        for r,p in pads[n]:
            if not p.IsOnLayer(l): continue
            ia=p.HitTest(pcbnew.VECTOR2I(*a)); ic=p.HitTest(pcbnew.VECTOR2I(*c))
            if ia==ic: continue
            q,o=(a,c) if ia else (c,a)
            P=(p.GetPosition().x,p.GetPosition().y)
            bb=p.GetBoundingBox(); W,H=bb.GetWidth(),bb.GetHeight()
            dx,dy=V(q,o); ln=math.hypot(dx,dy)
            off=abs((P[0]-q[0])*dy-(P[1]-q[1])*dx)/ln
            elong = max(W,H)>1.7*min(W,H)
            half = min(W,H)/2
            if elong:
                axis = 0 if W>H else 1
                if abs((dy,dx)[axis])<1000: bad = off>30000                    # along the pad: on its long axis
                else: bad = abs(q[1-axis]-P[1-axis])>min(200000, max(30000, half-w/2+10000)) and len(ends[n,l,q])==1
            else:
                bad = off>30000 and (off + w/2 > half + 10000 or not any(math.dist(e, P)<30000 for e in chain_ends(n,l,q,p)))
            if bad: add("pad",n,l,q,"%s.%s entered %.3f off centre (%.2f mm track, pad %.2fx%.2f)"%(r,p.GetNumber(),off/M,w/M,W/M,H/M))
    return sorted(set(res),key=str)
def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "kicad", "steno.kicad_pcb"))
    ap.add_argument("--list", nargs="?", const="all", help="print every finding, or those of one kind")
    a = ap.parse_args()
    r = flaws(pcbnew.LoadBoard(a.pcb))
    for x in r:
        if a.list in ("all", x[0]):
            print("%-8s %-14s %-5s (%.3f, %.3f) %s" % x)
    print("joints:", ", ".join("%s %d" % (k, n) for k, n in sorted(collections.Counter(x[0] for x in r).items())) or "clean")


if __name__ == "__main__":
    main()

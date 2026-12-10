#!/usr/bin/env python3
"""Join J2's ground pad (no zone connection, tools/generate.py) to a GND via near it by a 0.3 mm track.

    python3 tools/j2_ground.py IN.kicad_pcb OUT.kicad_pcb"""
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402

b = pcbq.load(sys.argv[1])
V = pcbnew.VECTOR2I
p=b.FindFootprintByReference('J2').FindPadByNumber('5')
p.SetLocalZoneConnection(pcbnew.ZONE_CONNECTION_NONE)
c=p.GetPosition(); gnd=p.GetNetCode()
for t in b.GetTracks():
    if t.GetNetCode()==gnd and t.GetClass()=='PCB_TRACK' and t.GetEffectiveShape().Collide(p.GetEffectiveShape(t.GetLayer()),0): print('existing track',b.GetLayerName(t.GetLayer()))
pads=[q for f in b.GetFootprints() for q in f.Pads()]; tr=list(b.GetTracks())
vias=[t for t in tr if t.GetClass()=='PCB_VIA' and t.GetNetCode()==gnd and (t.GetPosition()-c).EuclideanNorm()<5*M]
def clear(a,e,layer):
    s=pcbnew.SHAPE_SEGMENT(a,e,int(0.3*M))
    for q in pads:
        if q.GetNetCode()!=gnd and (q.IsOnLayer(layer) and q.GetEffectiveShape(layer).Collide(s,int(0.15*M)) or q.HasHole() and q.GetEffectiveHoleShape().Collide(s,int(0.25*M))): return False
    return not any(t.GetNetCode()!=gnd and (t.GetClass()=='PCB_VIA' or t.GetLayer()==layer) and t.GetEffectiveShape().Collide(s,int(0.15*M)) for t in tr)
best=None
for v in vias:
    q=v.GetPosition(); dx,dy=q.x-c.x,q.y-c.y; d=min(abs(dx),abs(dy)); di=(int(math.copysign(d,dx)),int(math.copysign(d,dy)))
    for X in (V(c.x+di[0],c.y+di[1]),V(q.x-di[0],q.y-di[1])):
        for L in (pcbnew.F_Cu,pcbnew.B_Cu):
            if clear(c,X,L) and clear(X,q,L):
                k=(q-c).EuclideanNorm()
                if best is None or k<best[0]: best=(k,X,q,L)
print('vias near',len(vias),'path',bool(best))
if best:
    _,X,q,L=best
    for a,e in ((c,X),(X,q)):
        if (a-e).EuclideanNorm()>1000:
            t=pcbnew.PCB_TRACK(b); t.SetStart(a); t.SetEnd(e); t.SetLayer(L); t.SetWidth(int(0.3*M)); t.SetNetCode(gnd); b.Add(t)
    print(b.GetLayerName(L),q.x/M,q.y/M)
pcbnew.ZONE_FILLER(b).Fill(b.Zones())
b.Save(sys.argv[2]); sys.stdout.flush(); os._exit(0)

"""STEP assembly writer with real instancing (one prototype per repeated part, placed by location),
so 76 switches and 76 caps cost one shape each in the file.  Uses OCP's XCAF directly."""
from OCP.IFSelect import IFSelect_RetDone
from OCP.Interface import Interface_Static
from OCP.Quantity import Quantity_Color, Quantity_TOC_RGB
from OCP.STEPCAFControl import STEPCAFControl_Writer
from OCP.STEPControl import STEPControl_AsIs
from OCP.TCollection import TCollection_ExtendedString
from OCP.TDataStd import TDataStd_Name
from OCP.TDocStd import TDocStd_Document
from OCP.TopLoc import TopLoc_Location
from OCP.XCAFDoc import XCAFDoc_ColorType, XCAFDoc_DocumentTool


def _name(label, text):
    TDataStd_Name.Set_s(label, TCollection_ExtendedString(text))


def write_assembly(model, path, name="steno-board"):
    doc = TDocStd_Document(TCollection_ExtendedString("XmlOcaf"))
    st = XCAFDoc_DocumentTool.ShapeTool_s(doc.Main())
    ct = XCAFDoc_DocumentTool.ColorTool_s(doc.Main())
    root = st.NewShape()
    _name(root, name)
    for p in model.parts:
        proto = st.AddShape(p["shape"].wrapped, False)
        _name(proto, p["name"])
        ct.SetColor(proto, Quantity_Color(*p["color"], Quantity_TOC_RGB), XCAFDoc_ColorType.XCAFDoc_ColorSurf)
        locs = p["locs"] if p["locs"] is not None else [None]
        refs = p.get("refs") or [p.get("ref", p["name"])] * len(locs)
        for loc, ref in zip(locs, refs):
            comp = st.AddComponent(root, proto, loc.wrapped if loc is not None else TopLoc_Location())
            _name(comp, "%s %s" % (p["name"], ref) if p["locs"] is not None else p["name"])
    st.UpdateAssemblies()
    w = STEPCAFControl_Writer()
    w.SetNameMode(True)
    w.SetColorMode(True)
    Interface_Static.SetCVal_s("write.step.schema", "AP214IS")
    Interface_Static.SetCVal_s("write.step.product.name", name)
    assert w.Transfer(doc, STEPControl_AsIs)
    assert w.Write(path) == IFSelect_RetDone, path

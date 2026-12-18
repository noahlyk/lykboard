"""Write docs/solder-groups.md (hand-soldering groups, need/bought counts, MPN and Mouser numbers).

Reads pcb/kicad/bom.csv, docs/order/lcsc.csv, docs/order/tracker.csv and docs/order/mouser-map.csv.
Run: python3 pcb/tools/make_solder_groups.py   (STENO_GROUPS_OUT=<file> writes elsewhere, used by the test)"""
import csv,os,re,sys,collections
R=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))+'/'
OUT=os.environ.get('STENO_GROUPS_OUT') or R+'docs/solder-groups.md'
def expand(s):
    out=[]
    for tok in s.split():
        m=re.match(r'^([A-Z]+)(\d+)-([A-Z]+)?(\d+)$',tok)
        if m: out+= [f"{m.group(1)}{i}" for i in range(int(m.group(2)),int(m.group(4))+1)]
        else: out.append(tok)
    return out
bom={}
for d in csv.DictReader(open(R+'pcb/kicad/bom.csv')): bom[d['supplier_pn'].split()[0]]=(int(d['qty']),d)
bought={}
for d in csv.DictReader(open(R+'docs/order/lcsc.csv')): bought[d['LCSC Part Number']]=int(d['Quantity'])
MOUSER={'STM32F723VET6':1,'USB4105-GF-A-060':3,'W25Q01JVZEIQ':1,'FSUSB42MUX':3}
# bought at Mouser: (MPN, Mouser number or '' when not recorded)
MOUSER_PN={'STM32F723VET6':('STM32F723VET6','511-STM32F723VET6'),'USB4105-GF-A-060':('USB4105-GF-A-060','640-USB4105-GF-A-060'),
           'W25Q01JVZEIQ':('W25Q01JVZEIQ',''),'FSUSB42MUX':('FSUSB42MUX','512-FSUSB42MUX')}
MAP={d['lcsc']:d for d in csv.DictReader(open(R+'docs/order/mouser-map.csv'))}
MARK={'exact':'exact','equivalent':'equivalent','not-found':'not found'}
# (name/MPN, package, refs, key)   key: LCSC C#, or 'M:<mpn>' mouser, or 'N:<text>' not bought
G=[
("A. USB-C entry","Build and test this first with no other chip fitted.",[
 ("USB4105-GF-A-060","USB-C receptacle","J1","M:USB4105-GF-A-060"),
 ("MF-NSMF075-2","fuse 1206","F1","C89653"),
 ("SMF5.0A","SOD-123F","D300","C151296"),
 ("USBLC6-2SC6","SOT-23-6","U303","C7519"),
 ("FSUSB42MUX","MSOP-10","U304","M:FSUSB42MUX"),
 ("5.1 k","0603","R301 R302","C23186"),
 ("1 u","0805","C330","C91186"),
 ("100 n (CL10B104KB8NNNC)","0603","C331","C14663")]),
("B. 3.3 V power and analog filter","Main 3.3 V LDO and the filter cluster that makes the F723 analog supply (they sit together at the top-left of the board).",[
 ("AP2114H-3.3TRG1","SOT-223","U301","C150716"),
 ("4.7 u","0805","C301 C323","C1779"),
 ("10 u","0805","C303 C304","C15850"),
 ("600R@100MHz ferrite","0805","FB1","C85837"),
 ("0.47 R","0805","R333","C25040"),
 ("100 n","0805","C305","C49678")]),
("C. F723 core","STM32F723, its crystal, decoupling and the sense resistors. J2 (SWD) is a pad row; a 1x5 1.27 mm header is optional.",[
 ("STM32F723VET6","LQFP-100","U300","M:STM32F723VET6"),
 ("25 MHz crystal","3225, 4-pin","Y1","C403946"),
 ("100 n (CL10B104KB8NNNC)","0603","C310 C311 C313 C320 C321 C322 C324 C325 C326","C14663"),
 ("12 p","0603","C327 C328","C1642"),
 ("1 u","0603","C312 C317 C318","C15849"),
 ("2.2 u","0603","C314 C315 C316","C23630"),
 ("4.7 u","0603","C319","C1705"),
 ("100 k","0603","R340 R341 R342","C25803"),
 ("3 k 0.1 %","0603","R330","C136963"),
 ("470 R","0603","R332","C23179"),
 ("5.1 k","0603","R331","C23186")]),
("D. Muxes","Ten 8:1 analog muxes between the sensor array and the F723.",[
 ("SN74LV4051APWR","TSSOP-16","U201-U210","C7793"),
 ("100 n","0805","C201-C210","C49678")]),
("E. ESP32 brain","ESP32-S3, its flash, crystal, decoupling and its own 3.3 V LDO (U402).",[
 ("ESP32-S3R8","QFN-56 (hand/hot air)","U400","C2913194"),
 ("W25Q01JVZEIQ","WSON-8","U401","M:W25Q01JVZEIQ"),
 ("40 MHz crystal","3225, 4-pin","Y400","C5444549"),
 ("100 n (CL05B104KO5NNNC)","0402","C401 C402 C404 C405 C407 C410","C1525"),
 ("10 u (CL05A106MQ5NUNC)","0402","C400","C15525"),
 ("1 u","0402","C403 C406","C52923"),
 ("22 p","0402","C430 C431","C1555"),
 ("100 k","0603","R400","C25803"),
 ("10 k","0603","R402 R403","C98220"),
 ("AP2114H-3.3TRG1","SOT-223","U402","C150716"),
 ("10 u","0805","C421","C15850"),
 ("1 u","0805","C420","C91186")]),
("F. Sensor array","One sensor, one resistor and two caps per key. Bag by row.",[
 ("SC4702SO-N-TR","SOT-23","U1-U76","C52993621"),
 ("2.2 k","0805","R1-R76","C17520"),
 ("100 n","0805","C1-C76","C49678"),
 ("22 n","0805","C101-C176","C107147")]),
("G. LED supply","Power switch and level shifter for the LED chain.",[
 ("TPS2553DBVR","SOT-23-6","U500","C55266"),
 ("SN74LV1T34DBVR","SOT-23-5","U501","C100024"),
 ("47 u","1206","C501","C96123"),
 ("100 n (CL10B104KB8NNNC)","0603","C500 C502","C14663"),
 ("75 k","0603","R500","C23242"),
 ("100 k","0603","R501 R503","C25803"),
 ("330 R","0603","R504","C105881")]),
("H. LEDs","Keep sealed until used (moisture-sensitive).",[
 ("SK6812MINI-E","through-board","LED1-LED76","C5149201"),
 ("100 n (CL10B104KB8NNNC)","0603","C601-C676","C14663")]),
("I. Later: battery and charger","Rev C wireless power. Not before the radio work.",[
 ("BQ24075RGTR","VQFN-16","U700","C15464"),
 ("AO3401A","SOT-23","Q700 Q703","C15127"),
 ("2N7002","SOT-23","Q701 Q702","C8545"),
 ("JST PH 2-pin SMD socket (no cell)","S2B-PH-SM4-TB","J700","C47647"),
 ("XKB5858-Z-F latching button (not on bom.csv)","SMD","SW700","C780036"),
 ("2.2 k","0603","R700 R701","C4190"),
 ("10 k","0603","R702 R713","C98220"),
 ("100 k","0603","R703 R705 R708","C25803"),
 ("1 M","0603","R706 R709 R710 R714","C22935"),
 ("68 k","0603","R707","C23231"),
 ("4.7 n","0603","C704","C1621"),
 ("100 n (CL10B104KB8NNNC)","0603","C703","C14663"),
 ("1 u","0805","C700","C91186"),
 ("10 u","0805","C701 C702","C15850"),
 ("LiPo YDL 403450 650 mAh, protected, JST PH","cell","(cell)","N:LiPo cell")]),
("J. Later: radio","Needs the E73 module.",[
 ("E73-2G4M08S1C","module","U800","N:E73"),
 ("32.768 kHz crystal","3215, 2-pin","Y800","C99010"),
 ("12 p","0603","C802 C803","C1642"),
 ("100 n (CL10B104KB8NNNC)","0603","C801","C14663"),
 ("10 u","0805","C800","C15850")]),
]
# inside each group: Mouser parts first, then LCSC lines by C number, then parts not bought yet
def _order(row):
    key=row[3]
    if key.startswith('M:'): return (0,0,key)
    if key.startswith('C'): return (1,int(key[1:]),key)
    return (2,0,key)
for _g in G: _g[2].sort(key=_order)
NOTBOUGHT={'N:E73':'NOT BOUGHT (2 in cart: Ebyte or RobotShop)','N:LiPo cell':'NOT BOUGHT (1 in cart: YDL)'}
def src(key):
    if key.startswith('M:'): return MOUSER[key[2:]], "Mouser","received 12-11"
    if key.startswith('N:'): return 0,"-",NOTBOUGHT[key]
    return bought[key],"LCSC "+key,"received 12-17"
def mouser(key):
    """(MPN, Mouser PN, match marker) for a group row key."""
    if key.startswith('M:'):
        m,pn=MOUSER_PN[key[2:]]; return m,(pn or "(Mouser, number not recorded)"),"bought at Mouser"
    if key.startswith('N:'): return "-","-","not bought"
    d=MAP[key]
    return d['mpn'],(d['mouser_pn'] or "(not recorded)"),MARK[d['match']]
need=collections.Counter(); 
o=[]
o.append("# Solder groups and parts counts\n")
o.append("Sorting list for hand-assembling the keyboard board (rev C, 76 keys). One bag or cup per group below, soldered in this order (A to H), with I and J left for the wireless work.\n")
o.append("**How to read the counts**\n")
o.append("- **Need** is the quantity on the board in this group, counted from `pcb/kicad/bom.csv` by reference designator.")
o.append("- **Bought** is the quantity actually ordered on that line (`docs/order/lcsc.csv`, `docs/order/purchased.md`, the Mouser order). It is the whole line: several groups share one line, so the totals table at the end shows what is left.")
o.append("- **Status** is what the order records say. The LCSC parcel (47 lines, ordered 12-13) and the Mouser parts are received (Mouser 12-11, LCSC 12-17). Count each bag against its Bought column as you open it.")
o.append("- **MPN**, **Mouser PN** and **Match** come from `docs/order/mouser-map.csv` (notes, product links and how each was checked are there). `exact` is the same MPN on Mouser, `equivalent` a same-spec part (see the note in the CSV), `not found` means no Mouser listing was found. A Mouser PN in brackets means it was not recorded (page exists but the number was not read, or no listing). All were read from search results, none from an opened product page, and nothing was bought or put in a cart: check the page before ordering.\n")
for name,note,rows in G:
    o.append(f"## {name}\n"); o.append(note+"\n")
    o.append("| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |")
    o.append("|---|---|---|---:|---:|---|---|---|---|---|")
    for p,pk,refs,key in rows:
        n=len(expand(refs)) if refs!='(cell)' else 1
        b,s,st=src(key); need[key]+=n
        mp,mn,mm=mouser(key)
        o.append(f"| {p} | {pk} | {refs} | {n} | {b} | {s} | {mp} | {mn} | {mm} | {st} |")
    o.append("")
# totals
o.append("## Totals per order line (whole board)\n")
o.append("| Line | Part | Need (all groups) | Bought | Spare | Note |")
o.append("|---|---|---:|---:|---:|---|")
names={}
for _,_,rows in G:
    for p,pk,refs,key in rows: names.setdefault(key,f"{p} ({pk})")
issues=[]
for key in sorted(need,key=lambda k:_order((0,0,0,k))):
    b,s,st=src(key); n=need[key]
    note=""
    if key in bom and bom[key][0]!=n and not key.startswith('M:'): issues.append((key,bom[key][0],n)); note="CHECK vs BOM %d"%bom[key][0]
    if b-n<0: note+=" SHORT"
    elif b-n==0: note+=" no spare"
    o.append(f"| {s if key[0]!='M' else 'Mouser'} | {names[key]} | {n} | {b} | {b-n} | {note.strip()} |")
o.append("")
o.append("## Mechanical and other (not soldered)\n")
o.append("From `docs/order/tracker.csv`, as of the last update. Nothing here is bought yet except the 10 sample switches.\n")
o.append("| Item | Need | Have | Still to buy | Status |")
o.append("|---|---:|---:|---:|---|")
for r in csv.DictReader(open(R+'docs/order/tracker.csv')):
    if r['phase']=='NEXT' and any(w in r['item'].lower() for w in ['jade','keycap','standoff','spacer','washer','screw','tape','feet','paint','case','spring','lipo','e73','pico']):
        o.append(f"| {r['item'][:110]} | {r['qty']} | {r['have']} | {r['still_need']} | {r['status']} |")
o.append("")
o.append("Generated by `pcb/tools/make_solder_groups.py` from `pcb/kicad/bom.csv`, `docs/order/lcsc.csv`, `docs/order/purchased.md`, `docs/order/mouser-map.csv` and `docs/order/tracker.csv`.\n")
open(OUT,'w').write("\n".join(o))
print("wrote",len(o),"lines; BOM mismatches:",issues)
# also: BOM keys not covered
cov=set(need)
for k,(q,d) in bom.items():
    if k not in cov and k.startswith('C'): print("BOM line not in any group:",k,d['value'],q)

# ---- docs/solder-bags.md: one bag per group, what to put in it (table-top sheet) ----
BAGS=os.environ.get('STENO_BAGS_OUT') or os.path.join(os.path.dirname(OUT),'solder-bags.md')
share=collections.defaultdict(list)
for name,note,rows in G:
    for pp,pk,refs,key in rows:
        share[key].append((name.split('. ',1)[0],len(expand(refs)) if refs!='(cell)' else 1,pp,pk))
shared={k:v for k,v in share.items() if len({x[0] for x in v})>1}
b=["# Bag sheet: one bag per group\n",
   "Pull exactly the **Take** count of each part into the group's bag, tick the box, and leave the rest of every line in its original LCSC or Mouser bag (that is your stock). Solder A to H now; I and J wait for the wireless work.",
   "Full detail (MPNs, Mouser numbers, totals): `docs/solder-groups.md`.\n"]
for name,note,rows in G:
    letter,title=name.split('. ',1)
    b.append(f"## Bag {letter}: {title}\n")
    b.append(note+"\n")
    b.append("| Done | Take | Part | Package | Refs | Pull from |")
    b.append("|:---:|---:|---|---|---|---|")
    for p,pk,refs,key in rows:
        n=len(expand(refs)) if refs!='(cell)' else 1
        if key.startswith('N:'): frm="NOT BOUGHT"
        elif key.startswith('M:'): frm="Mouser parts"
        else: frm="LCSC "+key
        mark=" (shared, see split table)" if key in shared else ""
        b.append(f"| ☐ | {n} | {p} | {pk} | {refs} | {frm}{mark} |")
    b.append("")
b.append("## Shared parts: one stock bag feeds several group bags\n")
b.append("These lines are needed in more than one group. Pull each bag's share from the same stock bag, then put the rest back.\n")
b.append("| Stock bag | Part | Split across bags | Total need | Bought | Left in stock |")
b.append("|---|---|---|---:|---:|---:|")
for key,v in sorted(shared.items(),key=lambda kv:_order((0,0,0,kv[0]))):
    tot=sum(x[1] for x in v); bb=src(key)[0]
    lab=("LCSC "+key) if key[0]=='C' else ("Mouser" if key.startswith('M:') else key)
    split=", ".join(f"{x[0]} {x[1]}" for x in v)
    b.append(f"| {lab} | {v[0][2]} ({v[0][3]}) | {split} | {tot} | {bb} | {bb-tot} |")
b.append("")
open(BAGS,'w').write("\n".join(b))

"""Adds tabular figures to DM Sans: glyphs zero.tnum..nine.tnum, each a digit centred in one shared advance
(`width`), and a GSUB `tnum` feature in every script/language system. Digits wider than `width` (only the zero)
are condensed horizontally about their centre to fit `width - side*2`."""
import sys, copy
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables import otTables as ot
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.pens.transformPen import TransformPen

src, dst, frac = sys.argv[1], sys.argv[2], float(sys.argv[3])
f = TTFont(src)
glyf, hmtx, cmap = f['glyf'], f['hmtx'], f.getBestCmap()
width = None
names = ['zero','one','two','three','four','five','six','seven','eight','nine']
order = f.getGlyphOrder()
width = round(hmtx['zero'][0] * frac)  # a fraction of the zero, the widest digit
gs = f.getGlyphSet()
new = {}
for n in names:
    adv, lsb = hmtx[n]
    g = glyf[n]; g.recalcBounds(glyf)
    ink = g.xMax - g.xMin
    side = min((adv - ink) / 2, 40)      # the digit's own side bearing, at most 40 units when it must condense
    scale = min(1.0, (width - 2 * side) / ink) if ink else 1.0
    cx = (g.xMin + g.xMax) / 2
    pen = TTGlyphPen(gs)
    # condense about the ink centre, then move the centre to width/2
    tp = TransformPen(pen, (scale, 0, 0, 1, width / 2 - cx * scale, 0))
    gs[n].draw(tp)
    ng = pen.glyph(); ng.recalcBounds(glyf)
    tn = n + '.tnum'
    new[tn] = (ng, (width, ng.xMin if ng.numberOfContours else 0), scale)
order = list(order) + list(new)
f.setGlyphOrder(order); glyf.glyphOrder = order
for tn, (g, m, s) in new.items():
    glyf.glyphs[tn] = g; hmtx[tn] = m
f['maxp'].numGlyphs = len(order)
if 'post' in f and f['post'].formatType == 2.0:
    f['post'].extraNames = getattr(f['post'], 'extraNames', [])
# GSUB: one single-substitution lookup, one `tnum` feature, added to every LangSys
gsub = f['GSUB'].table
sub = ot.SingleSubst(); sub.mapping = {n: n + '.tnum' for n in names}
lk = ot.Lookup(); lk.LookupType = 1; lk.LookupFlag = 0; lk.SubTable = [sub]; lk.SubTableCount = 1
gsub.LookupList.Lookup.append(lk); gsub.LookupList.LookupCount = len(gsub.LookupList.Lookup)
li = len(gsub.LookupList.Lookup) - 1
feat = ot.Feature(); feat.FeatureParams = None; feat.LookupListIndex = [li]; feat.LookupCount = 1
rec = ot.FeatureRecord(); rec.FeatureTag = 'tnum'; rec.Feature = feat
recs = gsub.FeatureList.FeatureRecord
recs.append(rec)
# FeatureList must be sorted by tag; remap LangSys indices after sorting
old = list(recs); recs.sort(key=lambda r: r.FeatureTag)
remap = {old.index(r): i for i, r in enumerate(recs)}
gsub.FeatureList.FeatureCount = len(recs)
new_idx = remap[len(old) - 1]
for sr in gsub.ScriptList.ScriptRecord:
    systems = ([sr.Script.DefaultLangSys] if sr.Script.DefaultLangSys else []) + [l.LangSys for l in sr.Script.LangSysRecord]
    for ls in systems:
        ls.FeatureIndex = sorted([remap[i] for i in ls.FeatureIndex if i in remap] + [new_idx])
        ls.FeatureCount = len(ls.FeatureIndex)
f.save(dst)
print(dst, {k: round(v[2], 3) for k, v in new.items() if v[2] < 1})

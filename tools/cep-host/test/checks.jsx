// --- project
var p = app.project; p.name + ' | seqs=' + p.sequences.numSequences + ' | root=' + p.rootItem.children.numItems
// --- tree
var out = []; var r = app.project.rootItem; for (var i = 0; i < r.children.numItems; i++) { var b = r.children[i]; out.push(b.name + '(' + b.type + ',' + b.children.numItems + ')'); } out.join(' ')
// --- active sequence
var s = app.project.activeSequence; s.name + ' v=' + s.videoTracks.numTracks + ' a=' + s.audioTracks.numTracks + ' tb=' + s.timebase + ' end=' + s.end
// --- clips
var s = app.project.activeSequence; var t = s.videoTracks[0]; var c = t.clips[1]; t.clips.numItems + ' ' + c.name + ' ' + c.start.seconds.toFixed(3) + '-' + c.end.seconds.toFixed(3) + ' in=' + c.inPoint.ticks + ' ' + c.projectItem.name + ' ' + c.mediaType
// --- components
var c = app.project.activeSequence.videoTracks[0].clips[0]; var m = c.components[0]; m.displayName + ': ' + m.properties.numItems + ' ' + m.properties[0].displayName + '=' + m.properties[0].getValue()
// --- set scale
var c = app.project.activeSequence.videoTracks[0].clips[0]; var p = c.components[0].properties; for (var i=0;i<p.numItems;i++) if (p[i].displayName=='Scale') { p[i].setValue(150, true); } var p2 = app.project.activeSequence.videoTracks[0].clips[0].components[0].properties; var v; for (var i=0;i<p2.numItems;i++) if (p2[i].displayName=='Scale') v = p2[i].getValue(); v
// --- playhead
var s = app.project.activeSequence; s.setPlayerPosition('' + (254016000000 * 2)); s.getPlayerPosition().seconds
// --- markers
var s = app.project.activeSequence; var n0 = s.markers.numMarkers; var m = s.markers.createMarker(3.5); m.name = 'via jsx'; m.comments = 'ok'; m.setColorByIndex(1); var f = s.markers.getFirstMarker(); var names=[]; while (f) { names.push(f.name + '@' + f.start.seconds.toFixed(2)); f = s.markers.getNextMarker(f); } n0 + '->' + s.markers.numMarkers + ' ' + names.join(',')
// --- in/out
var s = app.project.activeSequence; s.setInPoint(1); s.setOutPoint(4); s.getInPoint() + '..' + s.getOutPoint()
// --- selection
var c = app.project.activeSequence.videoTracks[0].clips[2]; c.setSelected(true, true); app.project.activeSequence.getSelection().length + ' ' + c.isSelected()
// --- rename
var c = app.project.activeSequence.videoTracks[0].clips[2]; c.name = 'Renomeado'; app.project.activeSequence.videoTracks[0].clips[2].name
// --- bins
var b = app.project.rootItem.createBin('JSX Bin'); b.name + ' ' + b.type + ' ' + app.project.rootItem.children.numItems
// --- overwrite
var s = app.project.activeSequence; var it = app.project.rootItem.children[0].children[0]; var n = s.videoTracks[1].clips.numItems; s.videoTracks[1].overwriteClip(it, 1.0); n + '->' + s.videoTracks[1].clips.numItems
// --- qe
app.enableQE(); var q = qe.project.getActiveSequence(); var t = q.getVideoTrackAt(0); q.name + ' items=' + t.numItems + ' first=' + t.getItemAt(0).name + ' fx=' + (qe.project.getVideoEffectByName('Gaussian Blur') ? 'yes' : 'no')
// --- qe add effect
app.enableQE(); var t = qe.project.getActiveSequence().getVideoTrackAt(0); t.getItemAt(0).addVideoEffect(qe.project.getVideoEffectByName('Gaussian Blur')); app.project.activeSequence.videoTracks[0].clips[0].components.numItems
// --- qe razor
app.enableQE(); var n = app.project.activeSequence.videoTracks[0].clips.numItems; qe.project.getActiveSequence().razor('00:00:01:00'); n + '->' + app.project.activeSequence.videoTracks[0].clips.numItems
// --- file + $
var f = new File(Folder.temp.fsName + '/jsx-test.txt'); f.open('w'); f.writeln('olá'); f.close(); f.open('r'); var l = f.readln(); f.close(); f.remove(); l + ' ' + $.fileName + ' ' + File('~/x').fsName
// --- csxs event
var e = new CSXSEvent(); e.type = 'com.test.evt'; e.data = 'hello'; e.dispatch(); 'sent'
// --- unknown member
app.project.activeSequence.getWorkAreaInPoint === undefined
// --- error
nonexistent.call()
// --- undo
app.enableQE(); qe.project.undo(); 'undone'

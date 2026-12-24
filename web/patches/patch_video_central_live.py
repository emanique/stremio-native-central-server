# Live subtitles (Central Subtitle "ao vivo") in stremio-video's HTML subtitles.
import sys
p = sys.argv[1]
s = open(p).read()
import os
ORIGINAL = p + '.official'
if 'isLiveSubtitlesTrack' in s:
    if not os.path.exists(ORIGINAL):
        sys.exit('patch_video_central_live: patched by an older version and no official copy in ' + ORIGINAL)
    patched, s = s, open(ORIGINAL).read()
else:
    patched = None
    open(ORIGINAL, 'w').write(s)
def edit(old, new):
    global s
    assert s.count(old) == 1, old[:70]
    s = s.replace(old, new)
edit("""        function getSubtitlesData(track, isFallback) {
            var url = isFallback ? track.fallbackUrl : track.url;
""", """        // Central Subtitle "ao vivo": the server makes these subtitles while the film plays,
        // so they are asked for again every few seconds with the current position (t).
        var liveSubtitlesTimer = null;
        function isLiveSubtitlesTrack(track) {
            return !!track && typeof track.url === 'string' && decodeURIComponent(track.url).indexOf('/central-live/') !== -1;
        }
        function liveSubtitlesURL(rawURL) {
            var seconds = Math.max(0, (getCurrentTime() || 0) / 1000).toFixed(1);
            try {
                var u = new URL(rawURL);
                var from = u.searchParams.get('from');
                if (from) {
                    var f = new URL(from);
                    f.searchParams.set('t', seconds);
                    u.searchParams.set('from', f.toString());
                } else {
                    u.searchParams.set('t', seconds);
                }
                u.searchParams.set('_', String(Date.now()));
                return u.toString();
            } catch (e) {
                return rawURL;
            }
        }
        function scheduleLiveSubtitles(track, requestId, firstLoad) {
            clearTimeout(liveSubtitlesTimer);
            liveSubtitlesTimer = null;
            if (!isLiveSubtitlesTrack(track)) return;
            liveSubtitlesTimer = setTimeout(function() {
                if (destroyed || requestId !== selectionRequestId || selectedTrackId !== track.id) return;
                fetch(liveSubtitlesURL(track.url))
                    .then(function(resp) {
                        if (!resp.ok) throw new Error(resp.status + ' (' + resp.statusText + ')');
                        return resp.arrayBuffer();
                    })
                    .then(function(buffer) {
                        return subtitlesParser.parse(subtitlesConverter.convert(decodeSubtitles(buffer, track.lang), null));
                    })
                    .then(function(result) {
                        if (destroyed || requestId !== selectionRequestId || selectedTrackId !== track.id) return;
                        cuesByTime = result;
                        lastTimeIndex = null;
                        forceRender = true;
                        startRenderLoop();
                        if (firstLoad) {
                            firstLoad = false;
                            events.emit('extraSubtitlesTrackLoaded', track);
                        }
                    })
                    .catch(function() {})
                    .then(function() {
                        scheduleLiveSubtitles(track, requestId, firstLoad);
                    });
            }, 2000);
        }
        function getSubtitlesData(track, isFallback) {
            var url = isFallback ? track.fallbackUrl : track.url;
            if (typeof url === 'string' && isLiveSubtitlesTrack(track)) {
                url = liveSubtitlesURL(url);
            }
""")
edit("""                    cuesByTime = result;
                    startRenderLoop();
                    setPreview();""", """                    cuesByTime = result;
                    startRenderLoop();
                    setPreview();
                    scheduleLiveSubtitles(track, currentRequestId);""")
edit("""                    reportSubtitleError(error, track);
                    return null;
                });
        }
        function getProp(""", """                    // Live subtitles: nothing to show yet is not a failure, they are asked for again.
                    if (isLiveSubtitlesTrack(track)) {
                        scheduleLiveSubtitles(track, currentRequestId, true);
                        return null;
                    }

                    reportSubtitleError(error, track);
                    return null;
                });
        }
        function getProp(""")
open(p, 'w').write(s)
print('already' if s == patched else 'ok')

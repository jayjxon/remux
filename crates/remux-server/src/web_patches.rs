/// CSS injected into `<head>` of every HTML response.
/// Targets stable `data-*` attributes and semantic class names rather than
/// minified JS internals, so it survives jellyfin-web bundle updates.
pub static CSS: &str = r##"
  /* ── Sidebar: whole sections ─────────────────────────────── */
  [aria-labelledby="plugins-subheader"]   { display: none !important; }

  /* ── Async media-sources spinner ─────────────────────────── */
  @keyframes remux-spin {
    to { transform: rotate(360deg); }
  }

  /* ── ElegantFin: pull logo up so it clears the play button (mobile only) ── */
  @media (max-width: 768px) {
    .detailLogo { top: 27vh !important; }
  }

  /* ── ElegantFin: reposition loading spinner ─────────────────── */
  .docspinner { top: 80px; right: 21px; left: unset; width: 46px; height: 46px; }

  /* ── Card listing: hide inline play button overlay ───────────── */
  .cardOverlayButton-br { display: none !important; }

  /* ── Play button: disabled by default, enabled when streams arrive ── */
  .detailPagePrimaryContainer .btnPlay {
    opacity: 0.4;
    pointer-events: none;
    cursor: default;
  }
  .detailPagePrimaryContainer.remux-streams-ready .btnPlay {
    opacity: 1;
    pointer-events: auto;
    cursor: pointer;
  }

  /* Keep the header's actual controls available to the pointer even when an
     older webOS engine leaves a non-interactive state on the header shell. */
  html.layout-tv .skinHeader .headerTop,
  html.layout-tv .skinHeader .headerTabs,
  html.layout-tv .skinHeader button,
  html.layout-tv .skinHeader a,
  html.layout-tv .skinHeader [role="button"] {
    pointer-events: auto !important;
  }

  /* ── Subtitles: legible native-track captions ─────────────────── */
  /* Jellyfin's stylesheet makes ::cue transparent (its custom renderer
     supplies backgrounds from appearance settings), but HLS-rendition
     tracks render through ::cue directly: white text at network
     placements like line:80% then vanishes over bright lower-thirds
     (CBS News HD's white banner). Give native cues the standard
     caption background. */
  video.htmlvideoplayer::cue { background-color: rgba(0, 0, 0, 0.75) !important; }
"##;

/// JS injected before `</body>` of every HTML response.
/// Intercepts React Router (History API) navigation to /wizard and /dashboard
/// and redirects to our admin UI at /admin.
pub static JS: &str = r#"

(function () {
  var ADMIN = ['/wizard', '/dashboard'];

  function matchesAdmin(p) {
    for (var i = 0; i < ADMIN.length; i++) {
      var a = ADMIN[i];
      if (p === a || p.startsWith(a + '/') || p.startsWith(a + '?')) return true;
    }
    return false;
  }

  // Check both pathname and hash (createHashRouter stores route in hash)
  function checkUrl(url) {
    try {
      var u = new URL(String(url), location.href);
      if (matchesAdmin(u.pathname)) { location.replace('/admin'); return true; }
      if (u.hash) {
        var h = '/' + u.hash.replace(/^#\/?/, '');
        if (matchesAdmin(h)) { location.replace('/admin'); return true; }
      }
    } catch(e) {}
    return false;
  }

  function checkCurrent() {
    return checkUrl(location.href);
  }

  if (checkCurrent()) return;

  // Intercept React Router History API (covers both BrowserRouter and HashRouter)
  var _push = history.pushState.bind(history);
  var _replace = history.replaceState.bind(history);
  history.pushState = function(s, t, url) {
    if (url && checkUrl(url)) return;
    return _push(s, t, url);
  };
  history.replaceState = function(s, t, url) {
    if (url && checkUrl(url)) return;
    return _replace(s, t, url);
  };
  window.addEventListener('popstate', checkCurrent);
  window.addEventListener('hashchange', checkCurrent);
}());

(function () {
  var _get = Storage.prototype.getItem;
  Storage.prototype.getItem = function (key) {
    var val = _get.call(this, key);
    if (typeof key === 'string' && /maxbitrate-video-false/i.test(key) && (val === null || val === '15000')) {
      return '0';
    }
    return val;
  };
}());

// Live HLS is often played through /live.m3u8: jellyfin-web prefetches that
// variant playlist (to start the transcode before handing the player a URL)
// and then gives it to the player. A variant playlist cannot carry
// EXT-X-MEDIA subtitle renditions, so an HLS subtitle can never be selected
// there - neither at load time nor later from the subtitle menu, because the
// player has no subtitle track to switch to. The prefetch has already
// started the transcode when the player's src is assigned, so load the
// master for the actual playback: it lists the same variant plus the
// subtitle renditions.
(function () {
  function remuxLiveMasterUrl(url) {
    if (typeof url !== 'string') return url;
    if (!/\/videos\/[^/?#]+\/live\.m3u8/i.test(url)) return url;
    return url.replace(/\/live\.m3u8/i, '/master.m3u8');
  }

  try {
    var src = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'src');
    if (!src || !src.set) return;
    Object.defineProperty(HTMLMediaElement.prototype, 'src', {
      configurable: true,
      enumerable: src.enumerable,
      get: src.get,
      set: function (value) {
        try { value = remuxLiveMasterUrl(value); } catch (e) {}
        return src.set.call(this, value);
      }
    });
  } catch (e) {}
}());

// Async MediaSources loader for the item details page.
// Patches ApiClient.prototype.getItem (available via window.ApiClient) to skip
// stream loading on the initial fetch (RemuxSkipSources=true), making the server
// respond faster. For Movie/Episode a spinner appears while a second getItem call
// retrieves MediaSources and populates the track-selection UI.
(function () {
  var _videoNavCount = 0; // increments each time a video item page is entered

  function escHtml(s) {
    return String(s)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function getDetailsPage() {
    // Jellyfin caches views: multiple detail-page trees may exist in the DOM
    // (one per cached view). Anchor on the always-visible primary container and
    // use offsetParent to find the visible view.
    var all = document.querySelectorAll('.detailPagePrimaryContainer');
    for (var i = 0; i < all.length; i++) {
      if (all[i].offsetParent !== null) return all[i].querySelector('.detailPagePrimaryContent');
    }
    return null;
  }

  function getVisiblePrimaryContainer() {
    var all = document.querySelectorAll('.detailPagePrimaryContainer');
    for (var i = 0; i < all.length; i++) {
      if (all[i].offsetParent !== null) return all[i];
    }
    return null;
  }

  function hideTrackControls(page) {
    var form = page.querySelector('.trackSelections');
    if (!form) return;
    var containers = form.querySelectorAll('.selectSourceContainer, .selectVideoContainer, .selectAudioContainer, .selectSubtitlesContainer');
    for (var i = 0; i < containers.length; i++) containers[i].classList.add('hide');
  }

  function showSpinner(page) {
    removeSpinner(page);
    var form = page.querySelector('.trackSelections');
    if (!form) return;
    // Hide the stub-rendered selects but keep the outer panel: the spinner
    // renders inside it, centered like the track fields do after load.
    hideTrackControls(page);
    var spin = document.createElement('div');
    spin.className = 'remux-sources-loading';
    // margin:auto centres the item in any flex or block context the theme uses
    spin.style.cssText = 'width:1.4em;height:1.4em;border:2px solid rgba(255,255,255,0.2);border-top-color:rgba(255,255,255,0.8);border-radius:50%;animation:remux-spin 0.7s linear infinite;margin:0.4em auto;display:block;flex-shrink:0;';
    form.insertBefore(spin, form.firstChild);
    form.classList.remove('hide');
  }

  function removeSpinner(page) {
    var el = page.querySelector('.remux-sources-loading');
    if (el && el.parentNode) el.parentNode.removeChild(el);
    var noStreams = page.querySelector('.remux-no-streams');
    if (noStreams && noStreams.parentNode) noStreams.parentNode.removeChild(noStreams);
    // re-hide the form if sources haven't arrived yet
    var form = page.querySelector('.trackSelections');
    if (form && !form._remuxLoaded) form.classList.add('hide');
  }

  function showNoStreams(page) {
    removeSpinner(page);
    var form = page.querySelector('.trackSelections');
    if (!form) return;
    hideTrackControls(page);
    var msg = document.createElement('div');
    msg.className = 'remux-no-streams';
    msg.style.cssText = 'color:rgba(255,255,255,0.5);font-size:0.85em;text-align:center;padding:0.4em 0;';
    msg.textContent = 'No streams available';
    form.insertBefore(msg, form.firstChild);
    form.classList.remove('hide');
  }

  function disablePlayButton(page) {
    var container = page && page.closest('.detailPagePrimaryContainer');
    if (container) container.classList.remove('remux-streams-ready');
  }

  function enablePlayButton(page) {
    var container = page && page.closest('.detailPagePrimaryContainer');
    if (container) container.classList.add('remux-streams-ready');
  }

  function renderTracksForSource(page, mediaSources, selectedSourceId) {
    // Same guard as renderAsyncTrackSelections: the version-change handler
    // re-renders the track selects, and the observer must not loop on that.
    var form = page.querySelector('.trackSelections');
    if (form) form._remuxRendering = true;
    var source = null;
    for (var i = 0; i < mediaSources.length; i++) {
      if (mediaSources[i].Id === selectedSourceId) { source = mediaSources[i]; break; }
    }
    if (!source) source = mediaSources[0];
    var streams = source.MediaStreams || [];

    // Video — display-only, always disabled
    var videoTracks = streams.filter(function (s) { return s.Type === 'Video'; });
    var selVideo = page.querySelector('.selectVideo');
    if (selVideo.setLabel) selVideo.setLabel('Video');
    selVideo.innerHTML = videoTracks.map(function (v) {
      return '<option value="' + v.Index + '" selected>' + escHtml(v.DisplayTitle || v.Codec || String(v.Index)) + '</option>';
    }).join('');
    selVideo.setAttribute('disabled', 'disabled');
    page.querySelector('.selectVideoContainer').classList[videoTracks.length ? 'remove' : 'add']('hide');

    // Audio
    var audioTracks = streams.filter(function (s) { return s.Type === 'Audio'; });
    var selAudio = page.querySelector('.selectAudio');
    if (selAudio.setLabel) selAudio.setLabel('Audio');
    var defAudio = source.DefaultAudioStreamIndex;
    selAudio.innerHTML = audioTracks.map(function (v) {
      var sel = v.Index === defAudio ? ' selected' : '';
      return '<option value="' + v.Index + '"' + sel + '>' + escHtml(v.DisplayTitle || String(v.Index)) + '</option>';
    }).join('');
    selAudio[audioTracks.length > 1 ? 'removeAttribute' : 'setAttribute']('disabled', 'disabled');
    page.querySelector('.selectAudioContainer').classList[audioTracks.length ? 'remove' : 'add']('hide');

    // Subtitles
    var subTracks = streams.filter(function (s) { return s.Type === 'Subtitle'; });
    var selSubs = page.querySelector('.selectSubtitles');
    if (selSubs.setLabel) selSubs.setLabel('Subtitles');
    var defSub = source.DefaultSubtitleStreamIndex == null ? -1 : source.DefaultSubtitleStreamIndex;
    var offSel = defSub === -1 ? ' selected' : '';
    selSubs.innerHTML = '<option value="-1"' + offSel + '>Off</option>' + subTracks.map(function (v) {
      var sel = v.Index === defSub ? ' selected' : '';
      return '<option value="' + v.Index + '"' + sel + '>' + escHtml(v.DisplayTitle || String(v.Index)) + '</option>';
    }).join('');
    selSubs[subTracks.length ? 'removeAttribute' : 'setAttribute']('disabled', 'disabled');
    page.querySelector('.selectSubtitlesContainer').classList[subTracks.length ? 'remove' : 'add']('hide');
    if (form) setTimeout(function () { form._remuxRendering = false; }, 0);
  }

  // The core re-renders the track selects from its cached item (the fast item
  // with stub MediaSources) on player changes and cached-view restores, wiping
  // our real audio/subtitle dropdowns. Re-apply our loaded data whenever the
  // core touches the panel.
  function attachTrackSelectionsGuard(page) {
    var form = page.querySelector('.trackSelections');
    if (!form || form._remuxObsAttached) return;
    form._remuxObsAttached = true;
    var obs = new MutationObserver(function () {
      if (form._remuxRendering) return;
      if (!form._remuxLoaded) return;
      var ms = window._remuxCurrentMediaSources;
      if (!ms || !ms.length) return;
      renderAsyncTrackSelections(page, ms);
    });
    obs.observe(form, { childList: true, subtree: true });
  }

  function renderAsyncTrackSelections(page, mediaSources) {
    var form = page.querySelector('.trackSelections');
    if (!form) return;
    // Guard: the MutationObserver below must not react to our own renders.
    // Observer callbacks run as microtasks before the next macrotask, so a
    // setTimeout(0) clear happens after any observer callback queued by this
    // render has already run (and been skipped).
    form._remuxRendering = true;

    var selSrc = page.querySelector('.selectSource');
    var selectedId = mediaSources[0].Id;
    selSrc.innerHTML = mediaSources.map(function (v) {
      var sel = v.Id === selectedId ? ' selected' : '';
      return '<option value="' + escHtml(v.Id) + '"' + sel + '>' + escHtml(v.Name) + '</option>';
    }).join('');
    if (selSrc.setLabel) selSrc.setLabel('Version');
    page.querySelector('.selectSourceContainer').classList[mediaSources.length > 1 ? 'remove' : 'add']('hide');

    renderTracksForSource(page, mediaSources, selectedId);

    window._remuxCurrentMediaSources = mediaSources;
    form._remuxMediaSources = mediaSources;
    form._remuxLoaded = true;

    // Hide the whole panel when there are no meaningful choices:
    // single version, at most one audio track, and no subtitles.
    var source = mediaSources[0];
    var streams = source.MediaStreams || [];
    var hasChoice = mediaSources.length > 1
      || streams.filter(function (s) { return s.Type === 'Audio'; }).length > 1
      || streams.some(function (s) { return s.Type === 'Subtitle'; });
    if (hasChoice) {
      form.classList.remove('hide');
    } else {
      form.classList.add('hide');
    }

    setTimeout(function () { form._remuxRendering = false; }, 0);
  }

  // Adds a second change listener that re-renders stream dropdowns when the user picks
  // a different version. The original listener throws because self._currentPlaybackMediaSources
  // is null (renderTrackSelections was called without MediaSources), but our listener runs
  // after the throw and renders correctly from window._remuxCurrentMediaSources.
  function attachSourceChangeHandler(page) {
    var sel = page.querySelector('.selectSource');
    if (sel._remuxHandlerAttached) return;
    sel._remuxHandlerAttached = true;
    sel.addEventListener('change', function () {
      var ms = window._remuxCurrentMediaSources;
      if (!ms) return;
      renderTracksForSource(page, ms, sel.value);
    });
  }

  function patchApiClientProto(apiClient) {
    var proto = Object.getPrototypeOf(apiClient);
    if (!proto || proto._remuxGetItemPatched) return;
    proto._remuxGetItemPatched = true;

    // Only getItem owns the follow-up MediaSources request below. Generic item
    // fetches must remain intact: reducing one to ChildCount would leave callers
    // that bypass getItem with a permanent stub and no source picker.
    proto.getItem = function (userId, itemId) {
      var self = this;
      // Guard: itemId may be non-string (e.g. undefined) when called from list-view play buttons.
      if (typeof itemId !== 'string') {
        return self.getJSON(self.getUrl('Users/' + userId + '/Items/' + itemId));
      }
      var capturedId = itemId;
      // Strip dashes so we can match against both UUID formats in the URL.
      var capturedIdNoDash = itemId.replace(/-/g, '');
      var baseUrl = self.getUrl('Users/' + userId + '/Items/' + itemId);
      var sep = baseUrl.indexOf('?') >= 0 ? '&' : '?';
      var fastUrl = baseUrl + sep + 'RemuxSkipSources=true';

      // True when the current URL belongs to this item's detail page.
      // Related-item fetches (next-up cards, season metadata, previews) have IDs
      // that do not appear in the URL, so this returns false for them.
      function isCurrentPage() {
        var h = location.href;
        return h.indexOf(capturedId) !== -1 || h.indexOf(capturedIdNoDash) !== -1;
      }

      // True once the visible details page shows this item's loaded sources.
      function pageShowsItem() {
        var page = getDetailsPage();
        var form = page && page.querySelector('.trackSelections');
        return !!form && form._remuxItemId === capturedIdNoDash;
      }

      // Only the fetch that opens the page takes the fast path. A later getItem
      // for the item already on screen (Media info dialog, refresh after marking
      // played) gets the item as Jellyfin returns it: the stub would leave the
      // dialog without container, size or streams.
      if (isCurrentPage() && pageShowsItem()) {
        return self.getJSON(baseUrl);
      }

      return self.getJSON(fastUrl).then(function (item) {
        var type = item && item.Type;
        var isMovieOrEpisode = (type === 'Movie' || type === 'Episode');
        // Skip everything for related-item fetches — only process the item whose
        // ID is reflected in the current page URL.
        if (!isCurrentPage()) return item;

        // Shared helper: enable the play button on the VISIBLE primary container.
        // Jellyfin caches old views in the DOM (hidden), so querySelector('.detailPagePrimaryContainer')
        // may return a hidden old view's container. We use offsetParent to find the visible one.
        function watchAndEnable() {
          var seen = new WeakSet();
          function tryEnable() {
            if (!isCurrentPage()) { wObs.disconnect(); return; }
            var c = getVisiblePrimaryContainer();
            if (c && !seen.has(c)) { seen.add(c); c.classList.add('remux-streams-ready'); }
          }
          var wObs = new MutationObserver(function () { tryEnable(); });
          wObs.observe(document.body, { childList: true, subtree: true });
          tryEnable();
          setTimeout(function () { wObs.disconnect(); }, 5000);
        }

        if (!isMovieOrEpisode) {
          // Non-video (Series, Season, etc.): enable play button immediately.
          watchAndEnable();
        } else {
          // Video (Movie/Episode): load streams, then enable play button.
          var capturedNav = ++_videoNavCount;
          var sourcesUrl = baseUrl + sep + 'Fields=MediaSources';
          var sourcesFetch = self.getJSON(sourcesUrl);

          setTimeout(function () {
            if (!isCurrentPage()) return;
            var page = getDetailsPage();
            if (!page) return;
            var form = page.querySelector('.trackSelections');
            if (form && form._remuxNavCount === capturedNav) return;
            showSpinner(page);
          }, 0);

          sourcesFetch.then(function (full) {
            if (!isCurrentPage()) return;
            var ms = full && full.MediaSources;
            var streamsReady = ms && ms.length && full.LocationType !== 'Virtual';

            if (streamsReady) {
              // Enable the play button as soon as streams are confirmed.
              watchAndEnable();
            }

            // Best-effort: render the audio/subtitle track selector UI.
            (function apply() {
              if (!isCurrentPage()) return;
              var page = getDetailsPage();
              if (!page) { setTimeout(apply, 50); return; }
              var form = page.querySelector('.trackSelections');
              if (form && form._remuxNavCount === capturedNav) return;
              removeSpinner(page);
              if (streamsReady) {
                renderAsyncTrackSelections(page, ms);
                attachSourceChangeHandler(page);
                attachTrackSelectionsGuard(page);
                var f = page.querySelector('.trackSelections');
                if (f) {
                  f._remuxNavCount = capturedNav;
                  f._remuxItemId = capturedIdNoDash;
                }
              } else {
                showNoStreams(page);
              }
            }());
          }).catch(function () {
            if (!isCurrentPage()) return;
            var page = getDetailsPage();
            if (page) {
              var form = page.querySelector('.trackSelections');
              if (!form || !form._remuxLoaded) removeSpinner(page);
            }
          });
        }

        return item;
      });
    };
  }

  // Intercept the exact moment window.ApiClient is assigned by ServerConnections.
  // This runs synchronously before any defer scripts, so the trap is in place
  // before the app initialises. No polling needed.
  var _realApiClient = null;
  try {
    Object.defineProperty(window, 'ApiClient', {
      configurable: true,
      get: function () { return _realApiClient; },
      set: function (v) {
        _realApiClient = v;
        if (v) patchApiClientProto(v);
      }
    });
  } catch (e) {
    // Fallback if defineProperty fails (property already sealed): poll instead.
    (function poll() {
      if (window.ApiClient) { patchApiClientProto(window.ApiClient); }
      else { setTimeout(poll, 50); }
    }());
  }

}());

// Jellyfin deliberately disables its global focus-follows-pointer behavior on
// webOS. Keep the Magic Remote pointer and keyboard focus aligned only for the
// shared header. Focusing a TV button scales it; some webOS versions then lose
// the native click between press and release because the target geometry moved.
// Capture that gesture and dispatch exactly one click to the pressed control.
(function () {
  if (!/(web0s|netcast)/i.test(navigator.userAgent || '')) return;

  var pressedHeaderControl = null;
  var pressedAt = null;
  var dispatchingHeaderClick = false;
  var lastActivatedHeaderControl = null;
  var suppressClickUntil = 0;
  var lastPointer = null;

  function hasOpenDialog() {
    var dialogs = document.querySelectorAll('.dialog');
    for (var i = 0; i < dialogs.length; i++) {
      if (!dialogs[i].classList.contains('hide')) return true;
    }
    return false;
  }

  function headerControlFrom(target) {
    var header = document.querySelector('.skinHeader');
    if (!header || !target || !header.contains(target)) return null;

    while (target && target !== header) {
      var tagName = target.tagName;
      if ((tagName === 'BUTTON'
          || tagName === 'A'
          || target.getAttribute('role') === 'button')
          && !target.disabled) {
        return target;
      }
      target = target.parentElement;
    }
    return null;
  }

  function eventPoint(event) {
    if (typeof event.clientX !== 'number' || typeof event.clientY !== 'number') return null;
    return { x: event.clientX, y: event.clientY, at: Date.now() };
  }

  function headerControlAtPoint(point) {
    var header = document.querySelector('.skinHeader');
    if (!header || !point) return null;
    var controls = header.querySelectorAll('button, a, [role="button"]');
    for (var i = 0; i < controls.length; i++) {
      var control = controls[i];
      if (control.disabled) continue;
      var rect = control.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0
          && point.x >= rect.left && point.x <= rect.right
          && point.y >= rect.top && point.y <= rect.bottom) {
        return control;
      }
    }
    return null;
  }

  function headerControlForEvent(event) {
    // Modal dialogs (including audio/subtitle action sheets) own the gesture.
    // Never route their pointer events through to a header control behind them.
    if (hasOpenDialog()) return null;
    var direct = headerControlFrom(event.target);
    if (direct) return direct;
    var point = eventPoint(event);
    return headerControlAtPoint(point || lastPointer);
  }

  function focusControl(control) {
    if (!control || document.activeElement === control) return;
    try {
      control.focus({ preventScroll: true });
    } catch (error) {
      control.focus();
    }
  }

  function focusHeaderControl(event) {
    var point = eventPoint(event);
    if (point) lastPointer = point;
    focusControl(headerControlForEvent(event));
  }

  function activateHeaderControl(control, event) {
    if (!control || !document.documentElement.contains(control)) return;
    if (event) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
    lastActivatedHeaderControl = control;
    suppressClickUntil = Date.now() + 500;
    dispatchingHeaderClick = true;
    try {
      control.click();
    } finally {
      dispatchingHeaderClick = false;
    }
  }

  function pressHeaderControl(event) {
    var point = eventPoint(event);
    if (point) lastPointer = point;
    var control = headerControlForEvent(event);
    if (!control || (typeof event.button === 'number' && event.button !== 0)) {
      pressedHeaderControl = null;
      pressedAt = null;
      return;
    }

    pressedHeaderControl = control;
    pressedAt = point;
    focusControl(control);
    event.preventDefault();
    event.stopImmediatePropagation();
  }

  function releaseHeaderControl(event) {
    var control = pressedHeaderControl;
    var start = pressedAt;
    pressedHeaderControl = null;
    pressedAt = null;
    if (hasOpenDialog()) return;
    if (!control || !document.documentElement.contains(control)) return;
    if (start && typeof event.clientX === 'number'
        && (Math.abs(event.clientX - start.x) > 24
            || Math.abs(event.clientY - start.y) > 24)) return;

    activateHeaderControl(control, event);
  }

  function routeHeaderClick(event) {
    if (dispatchingHeaderClick) return;
    if (hasOpenDialog()) return;
    var directControl = headerControlFrom(event.target);
    var control = directControl || headerControlForEvent(event);
    if (control === lastActivatedHeaderControl && Date.now() <= suppressClickUntil) {
      lastActivatedHeaderControl = null;
      event.preventDefault();
      event.stopImmediatePropagation();
      return;
    }
    // A webOS overlay can own the click target even when the pointer is visibly
    // over a header button. Resolve that button from the event coordinates.
    if (!directControl) activateHeaderControl(control, event);
  }

  function selectPointedHeaderControl(event) {
    var key = event.key || event.keyCode;
    if (key === 'ArrowLeft' || key === 'ArrowRight'
        || key === 'ArrowUp' || key === 'ArrowDown'
        || key === 37 || key === 38 || key === 39 || key === 40) {
      lastPointer = null;
      return;
    }
    if (key !== 'Enter' && key !== 13) return;

    var control = headerControlFrom(document.activeElement);
    if (!control && lastPointer && Date.now() - lastPointer.at <= 6000) {
      control = headerControlAtPoint(lastPointer);
    }
    if (!control) return;
    focusControl(control);
    activateHeaderControl(control, event);
  }

  document.addEventListener('pointerover', focusHeaderControl, true);
  document.addEventListener('pointermove', focusHeaderControl, true);
  document.addEventListener('pointerdown', pressHeaderControl, true);
  document.addEventListener('pointerup', releaseHeaderControl, true);
  document.addEventListener('pointercancel', function () {
    pressedHeaderControl = null;
    pressedAt = null;
  }, true);
  document.addEventListener('mouseover', focusHeaderControl, true);
  document.addEventListener('mousemove', focusHeaderControl, true);
  document.addEventListener('mousedown', pressHeaderControl, true);
  document.addEventListener('mouseup', releaseHeaderControl, true);
  document.addEventListener('click', routeHeaderClick, true);
  document.addEventListener('keydown', selectPointedHeaderControl, true);
}());

// Strip "Recently Added in " prefix from homescreen section titles, leaving only the library name.
(function () {
  var PREFIX = 'Recently Added in ';

  function clean(el) {
    var walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT, null, false);
    var node;
    while ((node = walker.nextNode())) {
      if (node.nodeValue && node.nodeValue.indexOf(PREFIX) === 0) {
        node.nodeValue = node.nodeValue.slice(PREFIX.length);
      }
    }
  }

  function processRoot(root) {
    if (!root.querySelectorAll) return;
    var els = root.querySelectorAll('.sectionTitle, .sectionTitleLink');
    for (var i = 0; i < els.length; i++) clean(els[i]);
    if (root.classList && (root.classList.contains('sectionTitle') || root.classList.contains('sectionTitleLink'))) {
      clean(root);
    }
  }

  new MutationObserver(function (mutations) {
    for (var i = 0; i < mutations.length; i++) {
      var added = mutations[i].addedNodes;
      for (var j = 0; j < added.length; j++) {
        if (added[j].nodeType === 1) processRoot(added[j]);
      }
    }
  }).observe(document.body, { childList: true, subtree: true });

  processRoot(document.body);
}());

// jellyfin-web has no handler for SubtitleDeliveryMethod=Hls: its own cue
// renderer only knows DeliveryUrl tracks, and hls.js only loads a subtitle
// rendition once its track is selected. Watch the subtitle action sheet (the
// one with an "Off" entry) and mirror the chosen stream index onto hls.js's
// matching subtitle track, matched through our /subs/{index}/ route.
//
// Nothing else selects the track: PlaybackInfo resolves no default subtitle
// for these sources, so a viewer whose subtitle mode asks for subtitles still
// starts with `hls.subtitleTrack == -1` and never requests the rendition.
// Mirror that mode too, so it works without opening the menu first.
(function () {
  var wanted = null; // null: untouched, -1: off, >= 0: MediaStream index
  var wantedLabel = null; // the menu entry's label, for native tracks
  var subtitleMode = null; // the user's SubtitleMode, once its user is loaded
  var modeAttempts = 0;

  function loadSubtitleMode() {
    if (subtitleMode !== null) return;
    // sync() runs every second: stop asking after a few failures instead of
    // hammering the API for a user that never answers.
    if (modeAttempts >= 5) return;
    try {
      var client = window.ApiClient;
      if (!client || typeof client.getCurrentUser !== 'function') return;
      modeAttempts += 1;
      Promise.resolve(client.getCurrentUser()).then(function (user) {
        var configuration = user && user.Configuration;
        var mode = configuration && configuration.SubtitleMode;
        if (typeof mode === 'string' && subtitleMode === null) subtitleMode = mode;
      }).catch(function () {});
    } catch (e) {}
  }

  // The stream index hls.js advertises for our rendition, or -1 for off.
  function autoIndex(hls) {
    loadSubtitleMode();
    if (subtitleMode === null) return null;
    if (subtitleMode === 'None') return -1;
    var tracks = hls.subtitleTracks || [];
    for (var i = 0; i < tracks.length; i++) {
      var match = /\/subs\/(?:upstream\/)?(\d+)\//i.exec(tracks[i].url || '');
      if (match) return parseInt(match[1], 10);
    }
    return null;
  }

  function hasSubtitleTrackSetter(candidate) {
    if (!candidate) return false;
    try {
      var descriptor = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(candidate), 'subtitleTrack');
      return !!(descriptor && descriptor.set);
    } catch (e) {
      return false;
    }
  }

  function hasSubtitleTrack(candidate) {
    if (!candidate) return false;
    try { return 'subtitleTrack' in candidate; } catch (e) { return false; }
  }

  function addCandidate(list, value) {
    if (!value) return;
    list.push(value);
    if (value._hlsPlayer && value._hlsPlayer !== value) list.push(value._hlsPlayer);
  }

  // jellyfin-web keeps hls.js on the htmlVideoPlayer plugin instance
  // (this._hlsPlayer in 12.4), not on the <video> element. Probe both, plus
  // whatever a build exposes on window, and prefer a real subtitleTrack
  // setter over a lookalike object.
  function hlsInstance(video) {
    var candidates = [];
    addCandidate(candidates, video && video._hlsPlayer);
    addCandidate(candidates, video && video._player);
    addCandidate(candidates, video && video.player);
    var manager = window.playbackManager || window._playbackManager || window.mediaPlayer;
    addCandidate(candidates, manager);
    try {
      addCandidate(candidates, manager && manager._currentPlayer);
      if (manager && typeof manager.currentPlayer === 'function') addCandidate(candidates, manager.currentPlayer());
      if (manager && typeof manager.getCurrentPlayer === 'function') addCandidate(candidates, manager.getCurrentPlayer());
    } catch (e) {}
    addCandidate(candidates, window.HtmlVideoPlayer);
    addCandidate(candidates, window.htmlVideoPlayer);
    var fallback = null;
    for (var i = 0; i < candidates.length; i++) {
      if (hasSubtitleTrackSetter(candidates[i])) return candidates[i];
      if (!fallback && hasSubtitleTrack(candidates[i])) fallback = candidates[i];
    }
    return fallback;
  }

  // The plugin instance is private, so also stamp the element when hls.js
  // attaches: window.Hls is assigned just before the player is constructed,
  // so wrapping attachMedia reaches every instance without touching
  // jellyfin-web's modules.
  function bindAttachedPlayers(Hls) {
    try {
      var proto = Hls && Hls.prototype;
      if (!proto || proto._remuxAttachBound) return;
      proto._remuxAttachBound = true;
      var attach = proto.attachMedia;
      if (attach) {
        proto.attachMedia = function (media) {
          try { if (media) media._hlsPlayer = this; } catch (e) {}
          return attach.apply(this, arguments);
        };
      }
      // hls.js loads its own playlists: a live variant URL never reaches the
      // <video> element's src setter, so rewrite it here too. The variant
      // cannot carry EXT-X-MEDIA subtitle renditions; the master can.
      var load = proto.loadSource;
      if (load) {
        proto.loadSource = function (url) {
          try {
            if (typeof url === 'string' && /\/videos\/[^/?#]+\/live\.m3u8/i.test(url)) {
              url = url.replace(/\/live\.m3u8/i, '/master.m3u8');
            }
          } catch (e) {}
          return load.call(this, url);
        };
      }
    } catch (e) {}
  }

  try {
    var realHls = window.Hls;
    Object.defineProperty(window, 'Hls', {
      configurable: true,
      get: function () { return realHls; },
      set: function (value) {
        realHls = value;
        bindAttachedPlayers(value);
      }
    });
    bindAttachedPlayers(realHls);
  } catch (e) {
    bindAttachedPlayers(window.Hls);
  }

  function hlsTrackIndex(hls, streamIndex) {
    var tracks = hls.subtitleTracks || [];
    for (var i = 0; i < tracks.length; i++) {
      var m = /\/subs\/(?:upstream\/)?(\d+)\//i.exec(tracks[i].url || '');
      if (m && parseInt(m[1], 10) === streamIndex) return i;
    }
    return -1;
  }

  // Native HLS (Safari, no hls.js) exposes a master's EXT-X-MEDIA subtitle
  // renditions as the <video> element's text tracks. jellyfin-web has no
  // handler for SubtitleDeliveryMethod.Hls on that path either, so the
  // chosen stream is mirrored onto the matching track by hand: by the menu
  // entry's label first, then by position when the track list is
  // unambiguous. This is renderer-agnostic: it applies whenever the
  // browser plays the master natively, AirPlay or not.
  function nativeSubtitleTracks(video) {
    var tracks = video && video.textTracks;
    var out = [];
    if (!tracks) return out;
    for (var i = 0; i < tracks.length; i++) {
      var kind = tracks[i].kind;
      if (kind === 'subtitles' || kind === 'captions') out.push(tracks[i]);
    }
    return out;
  }

  function normalizeLabel(text) {
    return String(text || '').toLowerCase().replace(/[^a-z0-9]+/g, ' ').trim();
  }

  function matchNativeTrack(video, label) {
    var tracks = nativeSubtitleTracks(video);
    var want = normalizeLabel(label);
    if (want) {
      for (var i = 0; i < tracks.length; i++) {
        if (normalizeLabel(tracks[i].label) === want) return tracks[i];
      }
      for (var j = 0; j < tracks.length; j++) {
        var have = normalizeLabel(tracks[j].label);
        if (have && (have.indexOf(want) >= 0 || want.indexOf(have) >= 0)) return tracks[j];
      }
    }
    return tracks.length === 1 ? tracks[0] : null;
  }

  function showNativeTrack(video, chosen) {
    var tracks = nativeSubtitleTracks(video);
    for (var i = 0; i < tracks.length; i++) {
      var mode = tracks[i] === chosen ? 'showing' : 'disabled';
      if (tracks[i].mode !== mode) tracks[i].mode = mode;
    }
  }

  function syncNative(video) {
    var tracks = nativeSubtitleTracks(video);
    if (!tracks.length) return;
    try {
      if (wanted === null) {
        loadSubtitleMode();
        if (subtitleMode === 'None') {
          showNativeTrack(video, null);
          return;
        }
        // The player picks the master's DEFAULT rendition itself; only
        // step in when it selected none and the mode asks for subtitles.
        for (var i = 0; i < tracks.length; i++) {
          if (tracks[i].mode === 'showing') return;
        }
        if (subtitleMode !== null) showNativeTrack(video, tracks[0]);
        return;
      }
      if (wanted < 0) {
        showNativeTrack(video, null);
        return;
      }
      var chosen = matchNativeTrack(video, wantedLabel);
      if (chosen) showNativeTrack(video, chosen);
    } catch (e) {}
  }

  function sync() {
    var videos = document.querySelectorAll('video');
    for (var v = 0; v < videos.length; v++) {
      var hls = hlsInstance(videos[v]);
      if (!hls) {
        syncNative(videos[v]);
        continue;
      }
      try {
        if (wanted === null) {
          // No choice yet: follow the user's subtitle mode for this player, so
          // a new item picks its own rendition index.
          var auto = autoIndex(hls);
          if (auto === null) continue;
          if (auto < 0) {
            hls.subtitleTrack = -1;
            hls.subtitleDisplay = false;
            continue;
          }
          var autoTrack = hlsTrackIndex(hls, auto);
          if (autoTrack < 0) continue;
          hls.subtitleTrack = autoTrack;
          hls.subtitleDisplay = true;
          continue;
        }
        if (wanted < 0) {
          hls.subtitleTrack = -1;
          hls.subtitleDisplay = false;
          continue;
        }
        var index = hlsTrackIndex(hls, wanted);
        if (index < 0) continue;
        hls.subtitleTrack = index;
        hls.subtitleDisplay = true;
      } catch (e) {}
    }
  }

  document.addEventListener('click', function (event) {
    var item = event.target && event.target.closest ? event.target.closest('.actionSheetMenuItem') : null;
    if (!item || !item.parentElement) return;
    // The subtitle sheet is the one with an "Off" entry; audio and quality
    // sheets also carry numeric data-ids.
    if (!item.parentElement.querySelector('.actionSheetMenuItem[data-id="-1"]')) return;
    var id = parseInt(item.getAttribute('data-id'), 10);
    if (isNaN(id)) return;
    if (id < 0) {
      wanted = -1;
      wantedLabel = null;
    } else {
      var found = false;
      var videos = document.querySelectorAll('video');
      for (var v = 0; v < videos.length && !found; v++) {
        var hls = hlsInstance(videos[v]);
        if (hls && hlsTrackIndex(hls, id) >= 0) {
          wanted = id;
          found = true;
        }
      }
      if (!found) {
        // Native HLS (Safari): there is no hls.js track list to verify the
        // choice against, so accept it for any player with subtitle tracks
        // and let syncNative match it by the menu entry's label.
        for (var n = 0; n < videos.length && !found; n++) {
          if (nativeSubtitleTracks(videos[n]).length) {
            wanted = id;
            wantedLabel = item.textContent;
            found = true;
          }
        }
      }
      if (!found) return;
    }
    sync();
  }, true);

  setInterval(sync, 1000);
}());

// Chrome builds a text track's cue boxes the first time it shows the track and
// only paints cues that already exist at that moment: hls.js does the
// opposite, selecting a rendition and appending its cues to a track that is
// already showing, so a live stream loads live cues that never become
// visible. Chrome also resolves ::cue styles when those boxes are built, which
// drops our caption background. Cycle the mode once per track when its first
// cue arrives, re-asserting the cue stylesheet first so the rebuilt boxes pick
// it up.
(function () {
  var STYLE_ID = 'remux-cue-style';
  var CUE_CSS =
    'video.htmlvideoplayer::cue{background-color:rgba(0,0,0,.75) !important;}';
  var rebuilt = typeof WeakSet === 'function' ? new WeakSet() : null;

  function assertCueStyle() {
    var stale = document.getElementById(STYLE_ID);
    if (stale && stale.parentNode) stale.parentNode.removeChild(stale);
    var style = document.createElement('style');
    style.id = STYLE_ID;
    style.textContent = CUE_CSS;
    (document.head || document.documentElement).appendChild(style);
  }

  function showCues(track) {
    assertCueStyle();
    try {
      track.mode = 'hidden';
      setTimeout(function () {
        try { track.mode = 'showing'; } catch (e) {}
      }, 0);
    } catch (e) {}
  }

  function repaint() {
    var videos = document.querySelectorAll('video');
    for (var v = 0; v < videos.length; v++) {
      var tracks = videos[v].textTracks;
      for (var i = 0; i < tracks.length; i++) {
        var track = tracks[i];
        if (track.kind !== 'subtitles' && track.kind !== 'captions') continue;
        if (track.mode !== 'showing') continue;
        if (track.kind === 'subtitles') normalize(track, videos[v].currentTime);
        // Wait for the first cue: showing an empty track is exactly the state
        // Chrome refuses to paint later.
        if (!track.cues || track.cues.length === 0) continue;
        if (rebuilt) {
          if (rebuilt.has(track)) continue;
          rebuilt.add(track);
        }
        showCues(track);
      }
    }
  }

  // A live rendition's repaint of the same screen arrives as a new cue before
  // the previous one ends, and Chrome paints every active cue, so the same
  // lines double up on screen. Keep at most one cue of a native subtitle
  // track visible at a time: an older cue ends where the next one starts, and
  // a cue left empty is dropped. The captions track is not touched: hls.js's
  // own 608 renderer overlaps one cue per line on purpose.
  // What a track has already shown, per track: hls.js remaps cue times per
  // fragment, so a screen can be appended again with a newer timestamp and
  // jump the captions backwards.
  var shown = typeof WeakMap === 'function' ? new WeakMap() : null;

  function words(text) {
    return text.split(/\s+/).filter(Boolean);
  }

  // The same screen one paint later: the text only grew.
  function grows(prev, next) {
    var a = words(prev).join(' ');
    var b = words(next).join(' ');
    return a.length > 0 && b.indexOf(a) === 0;
  }

  // The screen scrolled: the last line of `prev` opens `next`.
  function scrolls(prev, next) {
    var a = words(prev);
    var b = words(next);
    var max = Math.min(a.length, b.length);
    for (var k = max; k >= 2; k--) {
      var same = true;
      for (var i = 0; i < k; i++) {
        if (a[a.length - k + i] !== b[i]) { same = false; break; }
      }
      if (same) return true;
    }
    return false;
  }

  // `text` is part of a screen shown before (a remapped duplicate), not a
  // continuation of the one on screen now. Only a text that is *less*
  // complete than an earlier screen is a duplicate: a longer text that
  // starts with an earlier one is the next paint of the same screen.
  function isOldText(history, current, text) {
    for (var i = history.length - 1; i >= 0; i--) {
      var seen = history[i];
      if (!seen || seen === current) continue;
      var a = words(seen).join(' ');
      var b = words(text).join(' ');
      if (a.indexOf(b) === 0) return true;
    }
    return false;
  }

  function normalize(track, now) {
    var cues;
    try { cues = [].slice.call(track.cues); } catch (e) { return; }
    if (cues.length < 2) return;
    cues.sort(function (a, b) { return a.startTime - b.startTime; });
    var history = shown ? (shown.get(track) || []) : [];
    for (var h = 0; h < cues.length; h++) {
      if (cues[h].startTime > now) break;
      if (history[history.length - 1] !== cues[h].text) history.push(cues[h].text);
    }
    if (history.length > 60) history = history.slice(-60);
    if (shown) shown.set(track, history);
    for (var i = 0; i < cues.length; i++) {
      var a = cues[i];
      if (a.endTime < now - 1) continue;
      for (var j = i + 1; j < cues.length; j++) {
        var b = cues[j];
        if (b.endTime <= b.startTime) continue;
        if (b.startTime >= a.endTime) {
          var gap = b.startTime - a.endTime;
          // A short hole in a running sentence is a remapping artifact:
          // bridge it. An identical screen after a longer hole is a
          // duplicate: keep the first and swallow the second.
          if (gap <= 2.5 && (grows(a.text, b.text) || scrolls(a.text, b.text))) {
            try { a.endTime = b.startTime; } catch (e) {}
          } else if (gap <= 5 && a.text === b.text) {
            try { a.endTime = b.endTime; } catch (e) {}
            try { track.removeCue(b); } catch (e) {}
            continue;
          }
          break;
        }
        if (isOldText(history, a.text, b.text)) {
          try { track.removeCue(b); } catch (e) {}
          continue;
        }
        try { a.endTime = b.startTime; } catch (e) {}
        if (a.endTime <= a.startTime + 0.001) {
          try { track.removeCue(a); } catch (e) {}
          break;
        }
      }
    }
  }

  // Cleaning the track from an interval races hls.js's appends: for up to
  // half a second two cues are active at once and both are painted. Hook the
  // track's own addCue instead, so every cue is checked before it lands.
  function historyFor(track) { return shown ? (shown.get(track) || []) : []; }
  function saveHistory(track, history) {
    if (shown) shown.set(track, history.slice(-60));
  }

  // Returns false when `cue` should not be added at all.
  function adopt(track, cue) {
    if (!cue || cue.endTime <= cue.startTime) return false;
    var history = historyFor(track);
    var existing = [];
    try { existing = [].slice.call(track.cues); } catch (e) {}
    var previous = null;
    for (var i = 0; i < existing.length; i++) {
      var e = existing[i];
      if (e.endTime <= e.startTime) continue;
      if (e.endTime <= cue.startTime + 0.05 && (!previous || e.endTime > previous.endTime)) previous = e;
    }
    if (previous && previous.endTime < cue.startTime) {
      var gap = cue.startTime - previous.endTime;
      if (gap <= 2.5 && (grows(previous.text, cue.text) || scrolls(previous.text, cue.text))) {
        try { previous.endTime = cue.startTime; } catch (e) {}
      }
    }
    for (var j = 0; j < existing.length; j++) {
      var other = existing[j];
      if (other.endTime <= other.startTime) continue;
      if (cue.startTime >= other.endTime || cue.endTime <= other.startTime) continue;
      if (isOldText(history, other.text, cue.text)) return false;
      if (other.startTime < cue.startTime) {
        try { other.endTime = cue.startTime; } catch (e) {}
        if (other.endTime <= other.startTime + 0.001) {
          try { track.removeCue(other); } catch (e) {}
        }
      } else {
        // The cue already in the track starts later: keep the more complete
        // text and shorten this one to what is left.
        var oldText = words(other.text).join(' ');
        var newText = words(cue.text).join(' ');
        if (newText.indexOf(oldText) === 0) {
          try { track.removeCue(other); } catch (e) {}
        } else {
          cue.startTime = other.endTime;
          if (cue.endTime <= cue.startTime) return false;
        }
      }
    }
    if (history[history.length - 1] !== cue.text) history.push(cue.text);
    saveHistory(track, history);
    return true;
  }

  function hook(track) {
    if (track.__remuxHooked) return;
    track.__remuxHooked = true;
    var add = track.addCue.bind(track);
    track.addCue = function (cue) {
      if (!adopt(track, cue)) return;
      return add(cue);
    };
  }

  function watch() {
    repaint();
    var videos = document.querySelectorAll('video');
    for (var v = 0; v < videos.length; v++) {
      var tracks = videos[v].textTracks;
      for (var i = 0; i < tracks.length; i++) {
        var track = tracks[i];
        if (track.kind !== 'subtitles') continue;
        if (track.__remuxHooked) continue;
        hook(track);
        // Whatever hls.js appended before the hook existed.
        normalize(track, videos[v].currentTime);
      }
    }
  }

  setInterval(watch, 500);
}());

"#;

#[cfg(test)]
mod tests {
    use super::{CSS, JS};

    #[test]
    fn generic_item_transports_are_not_rewritten_to_source_stubs() {
        assert!(!JS.contains("proto.fetch = function"));
        assert!(!JS.contains("XMLHttpRequest.prototype.open = function"));
    }

    #[test]
    fn item_already_on_the_page_is_fetched_with_its_sources() {
        assert!(JS.contains("f._remuxItemId = capturedIdNoDash;"));
        assert!(JS.contains("if (isCurrentPage() && pageShowsItem()) {"));
        assert!(JS.contains("return self.getJSON(baseUrl);"));
    }

    /// jellyfin-web drops DeliveryMethod=Hls streams from its own cue
    /// renderer, and hls.js only loads a rendition once its track is
    /// selected: the patch has to select it from the master URL.
    #[test]
    fn hls_subtitle_selection_reaches_the_hls_js_track() {
        assert!(JS.contains("function hlsTrackIndex(hls, streamIndex)"));
        assert!(JS.contains("/\\/subs\\/(?:upstream\\/)?(\\d+)\\//i"));
        assert!(JS.contains("hls.subtitleTrack = index;"));
        assert!(JS.contains("hls.subtitleDisplay = true;"));
        // The subtitle sheet is recognised by its Off entry, not its
        // (translated) title.
        assert!(JS.contains(".actionSheetMenuItem[data-id=\"-1\"]"));
    }

    /// Native HLS (Safari) exposes the master's renditions as the element's
    /// text tracks, with no hls.js object to switch: the same menu choice has
    /// to reach the matching native track.
    #[test]
    fn native_hls_subtitle_selection_reaches_the_text_track() {
        assert!(JS.contains("function nativeSubtitleTracks(video)"));
        assert!(JS.contains("function matchNativeTrack(video, label)"));
        assert!(JS.contains("function showNativeTrack(video, chosen)"));
        assert!(JS.contains("function syncNative(video)"));
        assert!(JS.contains("if (!hls) {"));
        assert!(JS.contains("syncNative(videos[v]);"));
        // The menu entry's label is what a native track can be matched on.
        assert!(JS.contains("wantedLabel = item.textContent;"));
        assert!(JS.contains("wantedLabel = null;"));
        assert!(JS.contains("tracks[i].mode = mode;"));
        // The hls.js path is untouched.
        assert!(JS.contains("hls.subtitleTrack = autoTrack;"));
    }

    /// jellyfin-web 12.4 keeps hls.js on the player plugin instance, not the
    /// <video> element. The resolver must walk the plugin-shaped candidates
    /// (and anything exposed on window) and prefer the object that really has
    /// a subtitleTrack setter over a lookalike.
    #[test]
    fn hls_instance_lookup_prefers_a_subtitle_track_setter() {
        assert!(JS.contains("function hlsInstance(video)"));
        assert!(JS.contains("video && video._hlsPlayer"));
        assert!(JS.contains("video && video._player"));
        assert!(JS.contains("window.playbackManager"));
        assert!(JS.contains("manager._currentPlayer"));
        assert!(JS.contains("manager.currentPlayer()"));
        assert!(JS.contains("window.HtmlVideoPlayer"));
        assert!(JS.contains(
            "Object.getOwnPropertyDescriptor(Object.getPrototypeOf(candidate), 'subtitleTrack')"
        ));
        assert!(JS.contains("descriptor && descriptor.set"));
        assert!(JS.contains("'subtitleTrack' in candidate"));
        assert!(JS.contains(
            "if (hasSubtitleTrackSetter(candidates[i])) return candidates[i];"
        ));
        // The attachMedia bridge stamps the plugin instance onto the element.
        assert!(JS.contains("proto.attachMedia = function (media)"));
        assert!(JS.contains("media._hlsPlayer = this;"));
    }

    /// PlaybackInfo resolves no default subtitle for these sources, so the
    /// patch has to enable the rendition itself when the viewer's subtitle
    /// mode asks for subtitles.
    #[test]
    fn subtitle_mode_selects_the_rendition_before_any_manual_choice() {
        assert!(JS.contains("function autoIndex(hls)"));
        assert!(JS.contains("function loadSubtitleMode()"));
        assert!(JS.contains("client.getCurrentUser()"));
        assert!(JS.contains("configuration.SubtitleMode"));
        assert!(JS.contains("if (subtitleMode === 'None') return -1;"));
        assert!(JS.contains("if (wanted === null) {"));
        assert!(JS.contains("var autoTrack = hlsTrackIndex(hls, auto);"));
        // An untouched player follows the mode; a manual choice still wins.
        assert!(JS.contains("wanted = -1;"));
    }

    /// Chrome only paints a track whose cues existed when the track started
    /// showing, and snapshots `::cue` styles at the same moment. hls.js
    /// appends a live rendition's cues to an already-showing track, so the
    /// patch has to cycle the mode once per track and re-assert the cue
    /// stylesheet.
    #[test]
    fn native_subtitle_tracks_are_repainted_once_their_first_cue_arrives() {
        assert!(JS.contains("function repaint()"));
        assert!(JS.contains("function assertCueStyle()"));
        assert!(JS.contains("document.getElementById(STYLE_ID)"));
        assert!(JS.contains("track.mode = 'hidden';"));
        assert!(JS.contains("track.mode = 'showing';"));
        assert!(JS.contains("if (!track.cues || track.cues.length === 0) continue;"));
        assert!(JS.contains("rebuilt.has(track)"));
        assert!(JS.contains("setInterval(watch, 500);"));
        // The track is cleaned synchronously on addCue, not from the interval.
        assert!(JS.contains("track.addCue = function (cue) {"));
        assert!(JS.contains("if (!adopt(track, cue)) return;"));
        assert!(JS.contains("track.__remuxHooked = true;"));
        // The stylesheet the patch re-asserts must carry the caption
        // background itself: the injected CSS can be superseded at cue-box
        // build time, so it cannot be the only copy.
        assert!(JS.contains("background-color:rgba(0,0,0,.75) !important;"));
    }

    #[test]
    fn overlapping_native_subtitle_cues_are_normalized() {
        assert!(JS.contains("function normalize(track, now)"));
        // Only the VTT rendition track is normalized: hls.js's captions
        // renderer overlaps one cue per line by design.
        assert!(JS.contains(
            "if (track.kind === 'subtitles') normalize(track, videos[v].currentTime);"
        ));
        assert!(JS.contains("a.endTime = b.startTime;"));
        assert!(JS.contains("track.removeCue(a);"));
        // A remapped duplicate of a screen shown before is dropped, and a
        // short hole inside a running sentence is bridged.
        assert!(JS.contains("function isOldText(history, current, text)"));
        assert!(JS.contains("if (isOldText(history, a.text, b.text)) {"));
        assert!(JS.contains(
            "if (gap <= 2.5 && (grows(a.text, b.text) || scrolls(a.text, b.text))) {"
        ));
        assert!(JS.contains("} else if (gap <= 5 && a.text === b.text) {"));
        assert!(JS.contains(
            "var shown = typeof WeakMap === 'function' ? new WeakMap() : null;"
        ));
    }

    /// A variant playlist cannot carry EXT-X-MEDIA, so live playback has to
    /// load the master for a subtitle to be selectable at all.
    #[test]
    fn live_playback_loads_the_master_so_subtitles_can_be_selected() {
        assert!(JS.contains("function remuxLiveMasterUrl(url)"));
        assert!(JS.contains("/\\/videos\\/[^/?#]+\\/live\\.m3u8/i.test(url)"));
        assert!(JS.contains("url.replace(/\\/live\\.m3u8/i, '/master.m3u8')"));
        assert!(JS.contains("value = remuxLiveMasterUrl(value);"));
        assert!(JS.contains(
            "Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'src')"
        ));
    }

    #[test]
    fn webos_header_pointer_supports_pointer_mouse_and_select_events() {
        assert!(CSS.contains("html.layout-tv .skinHeader .headerTop"));
        assert!(CSS.contains("pointer-events: auto !important"));
        assert!(JS.contains("pressedHeaderControl = control;"));
        assert!(JS.contains("headerControlAtPoint"));
        assert!(JS.contains("addEventListener('pointerdown'"));
        assert!(JS.contains("selectPointedHeaderControl"));
        assert!(JS.contains("if (hasOpenDialog()) return null;"));
        assert!(
            JS.contains("var control = directControl || headerControlForEvent(event);")
        );
        assert!(JS.contains("control.click();"));
        assert!(JS.contains("routeHeaderClick"));
    }
}

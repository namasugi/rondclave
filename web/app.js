'use strict';

(() => {
  const fallback = document.getElementById('boot-fallback');
  const message = document.getElementById('boot-message');
  if (fallback) fallback.setAttribute('aria-busy', 'true');
  if (message) message.hidden = true;
})();

const bootClient = () => {
  // The browser holds only temporary view state. The server owns all permissions,
  // cursors, pause epochs and identities. Never render participant content as HTML.
  window.RondclaveSurface = wasm_bindgen.createSurface();
  globalThis.RondclaveUi = {
    ...wasm_bindgen,
    agentTypes: wasm_bindgen.getAgentTypes(),
    languageNames: wasm_bindgen.getLanguageNames(),
    settingsPages: wasm_bindgen.getSettingsPages(),
    applyLocaleToDocument: wasm_bindgen.applyLocaleToDocument,
    dateTime: wasm_bindgen.dateTime,
    locale: wasm_bindgen.locale,
    number: wasm_bindgen.number,
    quantity: wasm_bindgen.quantity,
    t: wasm_bindgen.t,
    agentTypeLabel: wasm_bindgen.agentTypeLabel,
    agentTypeGlyph: wasm_bindgen.agentTypeGlyph,
    formActionGlyph: wasm_bindgen.formActionGlyph,
    mountAuth: wasm_bindgen.mountAuth,
    mountChatShell: wasm_bindgen.mountChatShell,
    mountFeed: wasm_bindgen.mountFeed,
    mountLayers: wasm_bindgen.mountLayers,
    mountSettings: wasm_bindgen.mountSettings,
    mountRoomInfo: wasm_bindgen.mountRoomInfo,
    mountSidebar: wasm_bindgen.mountSidebar,
    mountMusePanel: wasm_bindgen.mountMusePanel,
  };
  window.RondclaveMarkdown = wasm_bindgen.createMarkdown();
  window.RondclaveMedia = wasm_bindgen.createMedia();
  window.RondclaveEmoji = wasm_bindgen.createEmoji(
    typeof emojiPalette !== 'undefined' && Array.isArray(emojiPalette) ? emojiPalette : []
  );
  wasm_bindgen.enhanceSelects();
  const {
    // Locale & shell helpers
    localDate, pluralRule, releaseFrom, isOwner,
    canWrite, scope, el, bindUiLabel,
    setFormInk, uiOption, icon, tone,
    portrait, deletedAccountBadge, authorDisplay, publicID,
    drawHandle, handle, displayName, nameLabel,
    button, inkMotion, pulseInk, clearNotice,
    notice,
    // Cache & auth lock
    dropCache, viewer, rememberPrivate, readPage,
    renderLock, acceptScreenKey,
    // API, controls & layers
    request, explain, run, controlNote,
    unknownControl, storageSize, showControl, checkControl,
    clearToken, bindLayer, placeAlert,
    // Settings, navigation & rooms
    installSettingsHeading, installSettingsBack, leaveManagementPage, goBackSettings,
    clearManagement, closeManagement, boardFace, boardTiming,
    installRoomInfo, resetRoomTitle, revealRoomTitle, navigate,
    toolbarPress, surfacePress, endSession, returnTarget,
    leaveScreen, drawRooms, installRoomOrder, deletionConfirmation,
    installRoomManagement, roomHint, editRoom, dismissCreate,
    rejected, updateCreate,
    // Participants & profiles
    clearRoomParticipants, loadRoomParticipants, inviteePerson, renderRoomParticipants,
    participants, acceptParticipants, syncDisplayNames, drawPortrait,
    invalidateProfile, setProfile, syncProfiles, loadPortrait,
    scheduleProfiles, updateProfileForm, resetProfileForm, stageAvatar,
    saveAvatar, closeAvatarMenu, placeAvatarMenu, followAvatarMenu,
    focusAvatarChoice, openAvatarMenu, displayAccount, closeProfileEditor,
    validateProfile,
    // Mentions & attachments
    mentionIDs, decorateMarkdown, mentionedAs, textWithMentions,
    closeMentions, mentionPrefix, chooseMention, mentionAuthor,
    selectCandidate, suggest, objectURL, release,
    releasePreviews, discardFiles, fileLabel, drawFiles,
    addFiles, placeAttachmentMenu, fitAttachmentMenu, openAttachmentMenu,
    preserveAttachmentFocus, stageFile, encodeBytes, encodeFile,
    cancelUploads, prepareUploads, paintThumbnail, fillThumbnails,
    loadThumbnail, attachments,
    // Messages, reactions & gestures
    closeEmojiDialog, myEmoji, closeActions, startReference,
    alignReply, clearReplyAlignment, mine, whoReacted,
    canPin, editable, parseTimestamp, actionMenu,
    pressReaction, popReaction, unstampReaction, updateReactions,
    readReactions, pollReactions, react, deletable,
    installPostDeletion, drawerEdgeInset, dismissSwipe, authorMentionButton,
    installRoomDrawer, renderDeleted, applyDeletions, referenceLabel,
    preview, receiptLabel, applyAiReadMark, updateBubbleFooter,
    updateAllBubbleFooters, patchMessageInPlace, closeMessageEditor, openMessageEditor,
    localizePost, populatePost, updatePostGroups, clearPostSpotlight,
    focusPost,
    // Feed, reads, bookmarks & switcher
    atBottom, hasNewerPosts, syncLatest, scheduleReads,
    exposedPosts, syncReads, mark, feedBox,
    validatePage, showSpeakers, renderWindow, updateRoomMeta,
    backToArchive, readRoomPage, loadRoomBookmarkIds, loadRoomPinIds,
    toggleBookmark, togglePin, markUnreadFromHere, openRoom,
    updateComposer, searchCount, jumpToPinnedMessage, openBookmarks,
    openMentions, openQuickSwitcher, selectQuickSwitcherItem,
    // Keys, sessions & Muse panel
    loadKeys, timeLabel, closeSessionConfirm, openSessionConfirm,
    connectionPolicy, agentTypeBadge, clearMusePanel, unmountMusePanel,
    musePanelConfig, base64urlEncode, base64urlDecode, verifyMuseOwner,
    mountOrRefreshMusePanel, copyAiInstructions, remoteMcpInstructions, localCliInstructions,
    // People, invites, inbox & webhooks
    installPeople, clearInvite, clearAccess, inviteInfo,
    issuedLink, openInbox, closeInbox, showBadge,
    drawBadge, installAppUpdater, clearInbox, updateInbox,
    managementStatus, clearManagementToken, drawManagementRequests, decideManagementRequest,
    managementToggle, drawManagementAudit, knownMethod, loadInbox,
    decideRequest, participantName, detail, hasActiveHostBinding,
    applyDeletedAgent, deleteAgent, rotateAgentButton, localTokenAction,
    changeAgent, changeMember, delegatedPermission, defaultPermission,
    drawAccess, clearWebhookSecret, clearWebhookEditor, webhookStatus,
    paintWebhook, updateWebhook, clearAgentInbox, drawInboxAgents,
    showAgentInbox, sameSubscription, editAgentInbox, updateGrant,
    // Room editor & agent keys
    canManageRoom, editingRoom, permissionButton, openRoomEditor,
    roomMuseCandidate, mutateRoomMuse, loadRoomSeats, drawInvitees,
    roomSeatForm, saveRoomSeat, showInitialAgentToken, manage,
    editAgentName, editAgentType, resetLegacyRoomKeys, resetRoomKeys,
    loadLegacyRoomKeys, revokeLegacyRoomKey, installRemoteMcpKeys, loadAgents,
    download, literal,
    // Sync, live stream & presence
    refresh, syncWatch, syncReceiptCounts, applySyncWatch,
    refreshView, visible, stopLive, connectLive,
    resumeLive, sendPresenceState, flushTypingIdle, pulseTyping,
    schedulePresenceCleanup, presenceItemNode, renderPresenceBar, applyPresenceFrame,
    // Delta transport & session lifecycle
    clearSessionExpiry, verifySessionExpired, armSessionExpiry, scheduleSessionExpiry,
    storeDeltaExpiry, stopDelta, retryDelta, downgradeDelta,
    loseDelta, acceptDeltaRooms, isOlderEdit, refreshEditedWindow,
    acceptDeltaMessage, scheduleQuotaWitness, applyDeltaPerson, applyDeltaFrame,
    flushDelta, receiveDelta, scheduleDeltaHealth, newDeltaPeer,
    launchDelta, launchNativeDelta, scheduleDeltaScope, sendDeltaScope,
    resumeDelta, start, passkeyRequest,
    // Keyboard & sheets
    growComposer, screenHeight, finishScreenMotion, revealKeyboardField,
    showKeyboardGeometry, reportedKeyboardInset, stopKeyboardProbe, followKeyboardViewport,
    fitScreen, requestScreenFit, scheduleScreenFit, anchorSheet,
    toolbarFrame, sheetMotion,
  } = wasm_bindgen;
  wasm_bindgen.bindApp({
    ...wasm_bindgen,
    // Custom default/rest wrappers override raw wasm_bindgen exports.
    animateKeyboardPadding,
    api,
    clearRoomPresence,
    closeAttachmentMenu,
    closeQuickSwitcher,
    closeRoomEditor,
    deleteAction,
    discardAccess,
    drawRoomMuse,
    fileBytes,
    inAppSwipeArea,
    invalidate,
    loadBookmarks,
    loadMentions,
    loadRoomPins,
    loadSessions,
    moveWindow,
    paintPeopleProfile,
    requestAgentInbox,
    setSidebarSearch,
    setUiLabel,
    showManagement,
    stopReplyGesture,
    get Date() { return typeof Date === 'undefined' ? undefined : Date; },
    get Math() { return typeof Math === 'undefined' ? undefined : Math; },
    get Number() { return typeof Number === 'undefined' ? undefined : Number; },
    get RondclaveUi() { return typeof RondclaveUi === 'undefined' ? undefined : RondclaveUi; },
    get WebSocket() { return typeof WebSocket === 'undefined' ? undefined : WebSocket; },
    get bindPasskeys() { return typeof bindPasskeys === 'undefined' ? undefined : bindPasskeys; },
    get clearTimeout() { return typeof clearTimeout === 'undefined' ? undefined : clearTimeout; },
    get confirm() { return typeof confirm === 'undefined' ? undefined : confirm; },
    get fetch() { return typeof fetch === 'undefined' ? undefined : fetch; },
    get location() { return typeof location === 'undefined' ? undefined : location; },
    get runningAppRelease() { return typeof runningAppRelease === 'undefined' ? undefined : runningAppRelease; },
    get setTimeout() { return typeof setTimeout === 'undefined' ? undefined : setTimeout; },
    get takePushLaunch() { return typeof takePushLaunch === 'undefined' ? undefined : takePushLaunch; },
    get window() { return typeof window === 'undefined' ? undefined : window; },
    get $() { return $; },
    get BYTE_LIMIT() { return BYTE_LIMIT; },
    get DELTA_ADMISSION() { return DELTA_ADMISSION; },
    get DELTA_HEARTBEAT_MS() { return DELTA_HEARTBEAT_MS; },
    get DELTA_TIMEOUT_MS() { return DELTA_TIMEOUT_MS; },
    get MAX_PENDING_DELTAS() { return MAX_PENDING_DELTAS; },
    get MAX_SESSION_TTL_S() { return MAX_SESSION_TTL_S; },
    get MAX_TIMEOUT_MS() { return MAX_TIMEOUT_MS; },
    get MiB() { return MiB; },
    get PART_BYTES() { return PART_BYTES; },
    get TYPING_IDLE_MS() { return TYPING_IDLE_MS; },
    get TYPING_PULSE_MS() { return TYPING_PULSE_MS; },
    get WINDOW_SIZE() { return WINDOW_SIZE; },
    get accessSnapshot() { return accessSnapshot; },
    set accessSnapshot(v) { accessSnapshot = v; },
    get accountDraft() { return accountDraft; },
    set accountDraft(v) { accountDraft = v; },
    get accountVersion() { return accountVersion; },
    set accountVersion(v) { accountVersion = v; },
    get active() { return active; },
    set active(v) { active = v; },
    get activeConnectMethod() { return activeConnectMethod; },
    set activeConnectMethod(v) { activeConnectMethod = v; },
    get agentBusy() { return agentBusy; },
    set agentBusy(v) { agentBusy = v; },
    get agentTypeGlyph() { return agentTypeGlyph; },
    get agentTypeLabel() { return agentTypeLabel; },
    get agentTypes() { return agentTypes; },
    get aiSeenSupported() { return aiSeenSupported; },
    set aiSeenSupported(v) { aiSeenSupported = v; },
    get all() { return all; },
    get appUpdate() { return appUpdate; },
    get attachmentActions() { return attachmentActions; },
    get attachmentAnchor() { return attachmentAnchor; },
    get attachmentEntry() { return attachmentEntry; },
    set attachmentEntry(v) { attachmentEntry = v; },
    get attachmentLayout() { return attachmentLayout; },
    set attachmentLayout(v) { attachmentLayout = v; },
    get attachmentMenu() { return attachmentMenu; },
    get attachmentResize() { return attachmentResize; },
    get attachmentTrigger() { return attachmentTrigger; },
    get auth() { return auth; },
    get authView() { return authView; },
    get avatarChoices() { return avatarChoices; },
    get avatarInputs() { return avatarInputs; },
    get avatarMenu() { return avatarMenu; },
    get avatarMenuSurface() { return avatarMenuSurface; },
    get avatarReset() { return avatarReset; },
    get avatarSources() { return avatarSources; },
    get avatarTypes() { return avatarTypes; },
    get bookmarksCursor() { return bookmarksCursor; },
    set bookmarksCursor(v) { bookmarksCursor = v; },
    get bookmarksVersion() { return bookmarksVersion; },
    set bookmarksVersion(v) { bookmarksVersion = v; },
    get cacheEpoch() { return cacheEpoch; },
    set cacheEpoch(v) { cacheEpoch = v; },
    get canStream() { return canStream; },
    get candidates() { return candidates; },
    set candidates(v) { candidates = v; },
    get changingLock() { return changingLock; },
    set changingLock(v) { changingLock = v; },
    get chatShell() { return chatShell; },
    get clock() { return clock; },
    get coarsePointer() { return coarsePointer; },
    get composing() { return composing; },
    set composing(v) { composing = v; },
    get control() { return control; },
    set control(v) { control = v; },
    get controlBusy() { return controlBusy; },
    set controlBusy(v) { controlBusy = v; },
    get controlKnown() { return controlKnown; },
    set controlKnown(v) { controlKnown = v; },
    get controlVersion() { return controlVersion; },
    set controlVersion(v) { controlVersion = v; },
    get createAttempt() { return createAttempt; },
    set createAttempt(v) { createAttempt = v; },
    get createDialog() { return createDialog; },
    get createMotion() { return createMotion; },
    get creating() { return creating; },
    set creating(v) { creating = v; },
    get dateTime() { return dateTime; },
    get deltaAttempt() { return deltaAttempt; },
    set deltaAttempt(v) { deltaAttempt = v; },
    get deltaEnabled() { return deltaEnabled; },
    set deltaEnabled(v) { deltaEnabled = v; },
    get deltaExpiry() { return deltaExpiry; },
    set deltaExpiry(v) { deltaExpiry = v; },
    get deltaExpiryDeadline() { return deltaExpiryDeadline; },
    set deltaExpiryDeadline(v) { deltaExpiryDeadline = v; },
    get deltaFailures() { return deltaFailures; },
    set deltaFailures(v) { deltaFailures = v; },
    get deltaPeer() { return deltaPeer; },
    set deltaPeer(v) { deltaPeer = v; },
    get deltaQuotaTimer() { return deltaQuotaTimer; },
    set deltaQuotaTimer(v) { deltaQuotaTimer = v; },
    get deltaRetry() { return deltaRetry; },
    set deltaRetry(v) { deltaRetry = v; },
    get deltaRoom() { return deltaRoom; },
    get deltaScopeTimer() { return deltaScopeTimer; },
    set deltaScopeTimer(v) { deltaScopeTimer = v; },
    get dirty() { return dirty; },
    set dirty(v) { dirty = v; },
    get downloading() { return downloading; },
    set downloading(v) { downloading = v; },
    get drafts() { return drafts; },
    get errors() { return errors; },
    get failures() { return failures; },
    set failures(v) { failures = v; },
    get feedView() { return feedView; },
    get focusRoot() { return focusRoot; },
    get followLayout() { return followLayout; },
    get formActionGlyph() { return formActionGlyph; },
    get fullDate() { return fullDate; },
    get fullFileCache() { return fullFileCache; },
    get grantRoster() { return grantRoster; },
    set grantRoster(v) { grantRoster = v; },
    get grants() { return grants; },
    set grants(v) { grants = v; },
    get handleField() { return handleField; },
    get headerStart() { return headerStart; },
    set headerStart(v) { headerStart = v; },
    get hintFor() { return hintFor; },
    get hintTransport() { return hintTransport; },
    set hintTransport(v) { hintTransport = v; },
    get imageTypes() { return imageTypes; },
    get inbox() { return inbox; },
    get inboxMotion() { return inboxMotion; },
    get inboxTrigger() { return inboxTrigger; },
    set inboxTrigger(v) { inboxTrigger = v; },
    get inboxVersion() { return inboxVersion; },
    set inboxVersion(v) { inboxVersion = v; },
    get installed() { return installed; },
    get inviteId() { return inviteId; },
    set inviteId(v) { inviteId = v; },
    get keyVersion() { return keyVersion; },
    set keyVersion(v) { keyVersion = v; },
    get layersView() { return layersView; },
    get limitHint() { return limitHint; },
    get liveProtocol() { return liveProtocol; },
    get liveTimer() { return liveTimer; },
    set liveTimer(v) { liveTimer = v; },
    get locale() { return locale; },
    get lockControl() { return lockControl; },
    get lockEnabled() { return lockEnabled; },
    set lockEnabled(v) { lockEnabled = v; },
    get lockPreference() { return lockPreference; },
    get lookup() { return lookup; },
    set lookup(v) { lookup = v; },
    get manageMotion() { return manageMotion; },
    get management() { return management; },
    get managementCount() { return managementCount; },
    set managementCount(v) { managementCount = v; },
    get managementNoticeRequests() { return managementNoticeRequests; },
    set managementNoticeRequests(v) { managementNoticeRequests = v; },
    get me() { return me; },
    set me(v) { me = v; },
    get mentionPattern() { return mentionPattern; },
    get mentionsCursor() { return mentionsCursor; },
    set mentionsCursor(v) { mentionsCursor = v; },
    get mentionsVersion() { return mentionsVersion; },
    set mentionsVersion(v) { mentionsVersion = v; },
    get messageFeed() { return messageFeed; },
    get mountMusePanel() { return mountMusePanel; },
    get musePanelHandle() { return musePanelHandle; },
    set musePanelHandle(v) { musePanelHandle = v; },
    get musePanelKey() { return musePanelKey; },
    set musePanelKey(v) { musePanelKey = v; },
    get museReauthAbort() { return museReauthAbort; },
    set museReauthAbort(v) { museReauthAbort = v; },
    get museStates() { return museStates; },
    get nameField() { return nameField; },
    get number() { return number; },
    get objectURLs() { return objectURLs; },
    get overflowFallback() { return overflowFallback; },
    set overflowFallback(v) { overflowFallback = v; },
    get overflowRoom() { return overflowRoom; },
    set overflowRoom(v) { overflowRoom = v; },
    get pageCache() { return pageCache; },
    get pageVersion() { return pageVersion; },
    set pageVersion(v) { pageVersion = v; },
    get passkeyEpoch() { return passkeyEpoch; },
    set passkeyEpoch(v) { passkeyEpoch = v; },
    get passkeyRekey() { return passkeyRekey; },
    set passkeyRekey(v) { passkeyRekey = v; },
    get pendingInvites() { return pendingInvites; },
    set pendingInvites(v) { pendingInvites = v; },
    get people() { return people; },
    get peopleConfirm() { return peopleConfirm; },
    get permissionLabels() { return permissionLabels; },
    get phone() { return phone; },
    get pinsCursor() { return pinsCursor; },
    set pinsCursor(v) { pinsCursor = v; },
    get pinsVersion() { return pinsVersion; },
    set pinsVersion(v) { pinsVersion = v; },
    get postDeletion() { return postDeletion; },
    get postSpotlightTimer() { return postSpotlightTimer; },
    set postSpotlightTimer(v) { postSpotlightTimer = v; },
    get presenceSupported() { return presenceSupported; },
    set presenceSupported(v) { presenceSupported = v; },
    get profileForm() { return profileForm; },
    get profiles() { return profiles; },
    get qsPreviousFocus() { return qsPreviousFocus; },
    set qsPreviousFocus(v) { qsPreviousFocus = v; },
    get quantity() { return quantity; },
    get quickSwitcherDialog() { return quickSwitcherDialog; },
    get reducedInkMotion() { return reducedInkMotion; },
    get refreshTail() { return refreshTail; },
    set refreshTail(v) { refreshTail = v; },
    get refreshing() { return refreshing; },
    set refreshing(v) { refreshing = v; },
    get remoteMcpKeys() { return remoteMcpKeys; },
    get reopen() { return reopen; },
    set reopen(v) { reopen = v; },
    get replyAlignment() { return replyAlignment; },
    set replyAlignment(v) { replyAlignment = v; },
    get requestedPause() { return requestedPause; },
    set requestedPause(v) { requestedPause = v; },
    get requests() { return requests; },
    get retryTimer() { return retryTimer; },
    set retryTimer(v) { retryTimer = v; },
    get roomDrawer() { return roomDrawer; },
    get roomEdit() { return roomEdit; },
    set roomEdit(v) { roomEdit = v; },
    get roomHeader() { return roomHeader; },
    get roomInfo() { return roomInfo; },
    get roomInfoView() { return roomInfoView; },
    get roomKeyBusy() { return roomKeyBusy; },
    set roomKeyBusy(v) { roomKeyBusy = v; },
    get roomKeySerial() { return roomKeySerial; },
    set roomKeySerial(v) { roomKeySerial = v; },
    get roomManagement() { return roomManagement; },
    get roomOrder() { return roomOrder; },
    get rooms() { return rooms; },
    set rooms(v) { rooms = v; },
    get roomsRevision() { return roomsRevision; },
    set roomsRevision(v) { roomsRevision = v; },
    get root() { return root; },
    get roster() { return roster; },
    set roster(v) { roster = v; },
    get rosterAt() { return rosterAt; },
    set rosterAt(v) { rosterAt = v; },
    get rosterGeneration() { return rosterGeneration; },
    set rosterGeneration(v) { rosterGeneration = v; },
    get rosterRoom() { return rosterRoom; },
    set rosterRoom(v) { rosterRoom = v; },
    get rosterVersion() { return rosterVersion; },
    set rosterVersion(v) { rosterVersion = v; },
    get scopeClockRefresh() { return scopeClockRefresh; },
    set scopeClockRefresh(v) { scopeClockRefresh = v; },
    get screenKey() { return screenKey; },
    set screenKey(v) { screenKey = v; },
    get searchLaunch() { return searchLaunch; },
    get searchToggle() { return searchToggle; },
    get searchTray() { return searchTray; },
    get selected() { return selected; },
    set selected(v) { selected = v; },
    get sessionConfirm() { return sessionConfirm; },
    get sessionConfirmPending() { return sessionConfirmPending; },
    set sessionConfirmPending(v) { sessionConfirmPending = v; },
    get sessionVersion() { return sessionVersion; },
    set sessionVersion(v) { sessionVersion = v; },
    get sessionVersionSeq() { return sessionVersionSeq; },
    set sessionVersionSeq(v) { sessionVersionSeq = v; },
    get settingsBack() { return settingsBack; },
    get settingsHeading() { return settingsHeading; },
    get settingsPages() { return settingsPages; },
    get settingsView() { return settingsView; },
    get sidebar() { return sidebar; },
    get sidebarFilter() { return sidebarFilter; },
    get sidebarTools() { return sidebarTools; },
    get sidebarView() { return sidebarView; },
    get stamp() { return stamp; },
    get stream() { return stream; },
    set stream(v) { stream = v; },
    get swipe() { return swipe; },
    set swipe(v) { swipe = v; },
    get syncVersion() { return syncVersion; },
    set syncVersion(v) { syncVersion = v; },
    get t() { return t; },
    get thumbCache() { return thumbCache; },
    get timer() { return timer; },
    set timer(v) { timer = v; },
    get typingIdleTimer() { return typingIdleTimer; },
    set typingIdleTimer(v) { typingIdleTimer = v; },
    get typingRoomId() { return typingRoomId; },
    set typingRoomId(v) { typingRoomId = v; },
    get typingSentAt() { return typingSentAt; },
    set typingSentAt(v) { typingSentAt = v; },
    get viewport() { return viewport; },
    get visiblePortraits() { return visiblePortraits; },
    get visibleThumbnails() { return visibleThumbnails; },
    get watchState() { return watchState; },
    set watchState(v) { watchState = v; },
    get webPush() { return webPush; },
  });
  const $ = id => wasm_bindgen.shellById(id);
  const all = selector => wasm_bindgen.shellAll(selector);
  const { t, dateTime, locale, number, quantity, agentTypes, agentTypeLabel, agentTypeGlyph, formActionGlyph, mountMusePanel } = RondclaveUi;
  const stamp = localDate({ month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' });
  const clock = localDate({ hour: '2-digit', minute: '2-digit' });
  const fullDate = localDate({ year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: '2-digit', second: '2-digit' });
  const phone = matchMedia('(max-width: 760px)');
  const focusRoot = document.documentElement;
  wasm_bindgen.initShellFocusTracking();

  const drafts = new Map();
  const requests = new Set();
  const WINDOW_SIZE = 150;
  let sessionVersion = 0;
  let me, control, active, createAttempt, timer;
  let controlVersion = 0, controlBusy = false, controlKnown = false, requestedPause;
  let creating = false, pageVersion = 0;
  let rooms = [], syncVersion = 0, rosterVersion = 0;
  let roomsRevision, watchState, deltaEnabled = false, hintTransport, passkeyRekey;
  let passkeyEpoch = 0;
  const liveProtocol = res => wasm_bindgen.liveProtocol(res);
  const hintFor = protocol => wasm_bindgen.hintFor(protocol);
  const canStream = init => wasm_bindgen.canStream(init);

  const { authView, chatShell, feedView, layersView, settingsPages, settingsView, roomInfoView, sidebarView } = wasm_bindgen.mountShellViews();

  function setUiLabel(node, message, ...controls) { return wasm_bindgen.setUiLabel(node, message, controls); }
  const reducedInkMotion = matchMedia('(prefers-reduced-motion: reduce)');
  const errors = wasm_bindgen.getShellErrors();

  const pageCache = new Map(), thumbCache = new Map(), fullFileCache = new Map();
  let cacheEpoch = 0;

  // The preference alone is durable. A lock-enabled browser must present
  // both its HttpOnly cookie and a per-document key from the verified login.
  const lockPreference = 'rondclave.returnLock';
  const lockControl = $('return-lock');
  let lockEnabled = false, changingLock = false, screenKey = '', reopen;
  wasm_bindgen.initLock();

  function api(op, data = {}) { return wasm_bindgen.api(op, data); }

  const management = $('management'), createDialog = $('create-dialog');
  const inbox = $('notifications');
  const createMotion = wasm_bindgen.initCreateMotion();
  const inboxMotion = wasm_bindgen.initInboxMotion();
  const manageMotion = wasm_bindgen.initManageMotion();
  const settingsHeading = wasm_bindgen.installSettingsHeading();
  const settingsBack = wasm_bindgen.installSettingsBack();
  const roomInfo = wasm_bindgen.installRoomInfo();
  const sidebar = $('sidebar'), searchTray = $('sidebar-search'), searchToggle = $('sidebar-search-toggle');
  const sidebarFilter = $('filter'), sidebarTools = $('sidebar-tools');
  const searchLaunch = wasm_bindgen.initSearchLaunch();
  function showManagement(next, toolbarSource, animateEntry = true) {
    return wasm_bindgen.showManagement(next, toolbarSource, animateEntry);
  }
  function setSidebarSearch(open, returnFocus = false, animate = !open) {
    return wasm_bindgen.setSidebarSearch(open, returnFocus, animate);
  }
  wasm_bindgen.initNav();
  wasm_bindgen.installOrderLifecycle();
  const roomOrder = installRoomOrder();
  const roomManagement = installRoomManagement();
  wasm_bindgen.installCreateRoom();
  const mentionPattern = /(^|[^a-zA-Z0-9_+./-])@([a-zA-Z0-9_-]{1,48})(?![a-zA-Z0-9_-])/g;
  let rosterGeneration = 0, roster, rosterRoom, rosterAt = 0, candidates = [], selected = 0, lookup = 0;

  const profiles = new Map();
  const avatarTypes = new Set(['image/png','image/jpeg','image/webp']);
  const visiblePortraits = wasm_bindgen.createVisiblePortraits();

  const avatarMenu = $('avatar-menu'), avatarMenuSurface = $('avatar-menu-surface');
  const avatarSources = $('avatar-sources'), avatarReset = $('avatar-reset');
  const avatarInputs = [$('avatar-photo'), $('avatar-camera'), $('avatar-file')];
  const avatarChoices = [...avatarSources.querySelectorAll('button')];

  let accountVersion = 0, accountDraft;
  const profileForm = $('profile-editor');
  const nameField = $('profile-name'), handleField = $('profile-handle');

  wasm_bindgen.initProfile();
  const MiB = 1024 * 1024, BYTE_LIMIT = 20 * MiB, PART_BYTES = 768 * 1024;
  const limitHint = t("attachment.hint");
  let downloading = false;
  const imageTypes = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);
  const objectURLs = new Set();
  const attachmentMenu = $('attach-menu');
  const attachmentTrigger = $('attach');
  const attachmentAnchor = attachmentTrigger.parentElement;
  const attachmentActions = [...attachmentMenu.querySelectorAll('button')];
  let attachmentLayout, attachmentEntry;
  function closeAttachmentMenu(restore = false) { return wasm_bindgen.closeAttachmentMenu(restore); }
  function fileBytes(file, seq, thumbnail = false) { return wasm_bindgen.fileBytes(file, seq, thumbnail); }
  const { attachmentResize, visibleThumbnails } = wasm_bindgen.initUploads();

  let replyAlignment;

  const coarsePointer = matchMedia('(pointer: coarse)');

  const postDeletion = installPostDeletion();
  function deleteAction(view, msg, slide = false) { return wasm_bindgen.deleteAction(view, msg, slide); }
  let swipe;
  function inAppSwipeArea(x, inset = 28) { return wasm_bindgen.inAppSwipeArea(x, inset); }
  function stopReplyGesture(animate = false) { return wasm_bindgen.stopReplyGesture(animate); }
  const messageFeed = $('feed');
  wasm_bindgen.installGestureListeners();
  const roomDrawer = installRoomDrawer();
  wasm_bindgen.installGestureGuards();
  let postSpotlightTimer;
  const followLayout = wasm_bindgen.installReads();
  function moveWindow(view, backward, follow = false) {
    return wasm_bindgen.moveWindow(view, backward, follow);
  }
  let composing = false;
  wasm_bindgen.initSend();
  let pinsCursor, pinsVersion = 0;
  function loadRoomPins(append = false) { return wasm_bindgen.loadRoomPins(append); }

  let bookmarksCursor, bookmarksVersion = 0;
  function loadBookmarks(append = false) { return wasm_bindgen.loadBookmarks(append); }

  let mentionsCursor, mentionsVersion = 0;
  function loadMentions(append = false) { return wasm_bindgen.loadMentions(append); }

  let qsPreviousFocus;
  const quickSwitcherDialog = $('quick-switcher');
  function closeQuickSwitcher(restoreFocus = true) { return wasm_bindgen.closeQuickSwitcher(restoreFocus); }

  let keyVersion = 0;

  const sessionConfirm = deletionConfirmation('session-confirm', t("security.revokeTitle"));
  let sessionConfirmPending, sessionVersionSeq = 0;
  function loadSessions(keepStatus = false) { return wasm_bindgen.loadSessions(keepStatus); }

  wasm_bindgen.initSavedControls();

  const permissionLabels = {
    get none() { return t("permission.none"); }, get read() { return t("permission.read"); },
    get write() { return t("permission.write"); }
  };
  // Deliberately narrow: a model name is never a transport capability.
  // Generic/manual tools are not offers of a provider-specific wake integration.
  let activeConnectMethod = '';
  let musePanelHandle, musePanelKey = '', museReauthAbort;

  const people = installPeople();
  let grants, grantRoster = [], accessSnapshot = '', inviteId;

  let inboxVersion = 0, pendingInvites = 0, managementCount = 0;
  let managementNoticeRequests = [];
  let inboxTrigger;
  const appUpdate = installAppUpdater();
  wasm_bindgen.initNotices();

  const peopleConfirm = wasm_bindgen.initPeople();

  function paintPeopleProfile(p, compact = false) {
    return wasm_bindgen.paintPeopleProfile(p, compact);
  }

  function requestAgentInbox(changes, refresh = false) {
    return wasm_bindgen.requestAgentInbox(changes, refresh);
  }

  let roomEdit;
  const museStates = new Set(['available', 'pending', 'active', 'paused']);
  let agentBusy = false;
  let roomKeySerial = 0, roomKeyBusy = false;
  function closeRoomEditor(restore = false) { return wasm_bindgen.closeRoomEditor(restore); }
  function drawRoomMuse(edit, restore = false) { return wasm_bindgen.drawRoomMuse(edit, restore); }
  function discardAccess(removed, changed = false) { return wasm_bindgen.discardAccess(removed, changed); }
  wasm_bindgen.initKeys();
  const remoteMcpKeys = installRemoteMcpKeys();
  wasm_bindgen.initAgents();
  let refreshTail = Promise.resolve();
  let stream, retryTimer, liveTimer, refreshing = false, dirty = false, failures = 0;
  function invalidate(delay = 180) { return wasm_bindgen.invalidate(delay); }
  let presenceSupported = false, aiSeenSupported = false, typingRoomId = null, typingSentAt = 0, typingIdleTimer = null;
  const TYPING_PULSE_MS = 3000;
  const TYPING_IDLE_MS = 4500;
  function clearRoomPresence(view = active) { return wasm_bindgen.clearRoomPresence(view); }
  wasm_bindgen.initRefresh();
  let deltaPeer, deltaRetry, deltaExpiry, deltaExpiryDeadline = 0, deltaFailures = 0, deltaAttempt = 0, deltaScopeTimer;
  let deltaQuotaTimer, scopeClockRefresh = false, overflowFallback = false, overflowRoom;
  const MAX_PENDING_DELTAS = 48;
  const DELTA_HEARTBEAT_MS = 45000;
  const DELTA_TIMEOUT_MS = 12000;
  const MAX_TIMEOUT_MS = 2147483647;
  const MAX_SESSION_TTL_S = 90 * 86400 + 3600;
  const DELTA_ADMISSION = /^rcd3_[a-f0-9]{108}$/;
  const deltaRoom = () => wasm_bindgen.deltaRoom();

  const auth = wasm_bindgen.createAuth();
  const webPush = wasm_bindgen.mountWebPush();
  wasm_bindgen.initSessionLogout();
  const root = document.documentElement;
  const viewport = window.visualViewport;
  const installed = matchMedia('(display-mode: standalone)');
  function animateKeyboardPadding(animate, typing, top, correction = 0) {
    return wasm_bindgen.animateKeyboardPadding(animate, typing, top, correction);
  }
  wasm_bindgen.initKeyboard();

  const roomHeader = wasm_bindgen.initSheet();
  let headerStart;
  if (typeof bindThemeControl === 'function') bindThemeControl();
};

const showBootFallback = () => {
  const fallback = document.getElementById('boot-fallback');
  const message = document.getElementById('boot-message');
  if (fallback) fallback.removeAttribute('aria-busy');
  if (message) message.hidden = false;
};

const loadClient = async () => {
  if (typeof takeClientBoot !== 'function') throw new Error('Client boot missing');
  const boot = takeClientBoot();
  if (!boot) throw new Error('Client boot missing');
  const { wasm, locale, localeTag } = boot;
  const [, messages] = await Promise.all([
    wasm_bindgen({ module_or_path: wasm }),
    locale,
  ]);
  await wasm_bindgen.prepareLocale(localeTag, messages);
};

loadClient().then(() => {
  try {
    bootClient();
  } catch (err) {
    showBootFallback();
    throw err;
  }
}, showBootFallback);

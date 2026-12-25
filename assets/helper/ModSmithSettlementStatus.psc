Scriptname ModSmithSettlementStatus extends Quest

Int[] Property MarkerIds Auto
Bool bPlayerEventRegistered = false

Event OnInit()
    Debug.Trace("ModSmith Settlement Status: OnInit (" + MarkerIds.Length + " markers)")
    RegisterEvents()
EndEvent

Event Actor.OnPlayerLoadGame(Actor akSender)
    RegisterEvents()
EndEvent

Function RegisterEvents()
    RegisterForMenuOpenCloseEvent("PauseMenu")
    RegisterForExternalEvent("OnMCMMenuOpen|ModSmithSettlementTools", "OnMCMMenuOpen")
    RegisterPlayerEvent()
EndFunction

Function RegisterPlayerEvent()
    if bPlayerEventRegistered || Game.GetPlayer() == None
        return
    endif
    RegisterForRemoteEvent(Game.GetPlayer(), "OnPlayerLoadGame")
    bPlayerEventRegistered = true
EndFunction

Int Function LiveStateFor(ObjectReference marker)
    if marker == None || !marker.IsMapMarkerVisible()
        return 0
    elseif marker.CanFastTravelToMarker()
        return 2
    else
        return 1
    endif
EndFunction

Function SyncLiveStatus()
    if !MCM.IsInstalled()
        return
    endif
    int count = MarkerIds.Length
    int changed = 0
    int i = 0
    while i < count
        int markerId = MarkerIds[i]
        ObjectReference marker = Game.GetForm(markerId) as ObjectReference
        string settingId = "iState_" + markerId + ":Settlements"
        int liveState = LiveStateFor(marker)
        if MCM.GetModSettingInt("ModSmithSettlementTools", settingId) != liveState
            MCM.SetModSettingInt("ModSmithSettlementTools", settingId, liveState)
            changed += 1
        endif
        i += 1
    endwhile
    if changed > 0
        MCM.RefreshMenu()
    endif
EndFunction

Function OnMCMMenuOpen(string modName)
    SyncLiveStatus()
    if MCM.IsInstalled()
        MCM.RefreshMenu()
    endif
EndFunction

Event OnMenuOpenCloseEvent(string asMenuName, bool abOpening)
    if asMenuName == "PauseMenu" && abOpening
        SyncLiveStatus()
    endif
EndEvent

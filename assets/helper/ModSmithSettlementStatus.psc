Scriptname ModSmithSettlementStatus extends Quest

Int[] Property MarkerIds Auto

Event OnInit()
    RegisterEvents()
EndEvent

Event Actor.OnPlayerLoadGame(Actor akSender)
    RegisterEvents()
EndEvent

Function RegisterEvents()
    RegisterForMenuOpenCloseEvent("PauseMenu")
    RegisterForExternalEvent("OnMCMMenuOpen|ModSmithSettlementTools", "OnMCMMenuOpen")
    RegisterForRemoteEvent(Game.GetPlayer(), "OnPlayerLoadGame")
    SyncLiveStatus()
EndFunction

Function SyncLiveStatus()
    int count = MarkerIds.Length
    int i = 0
    while i < count
        int markerId = MarkerIds[i]
        ObjectReference marker = Game.GetForm(markerId) as ObjectReference
        int liveState = ModSmithSettlementTools.LiveState(marker)
        MCM.SetModSettingInt("ModSmithSettlementTools", ModSmithSettlementTools.SettingIdFor(markerId), liveState)
        i += 1
    endwhile
EndFunction

Function OnMCMMenuOpen(string modName)
    SyncLiveStatus()
    MCM.RefreshMenu()
EndFunction

Event OnMenuOpenCloseEvent(string asMenuName, bool abOpening)
    if asMenuName == "PauseMenu" && abOpening
        SyncLiveStatus()
        MCM.RefreshMenu()
    endif
EndEvent

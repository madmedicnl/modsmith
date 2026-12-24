Scriptname ModSmithSettlementTools

; Live state values stored back into the MCM dropdown:
; 0 = Undiscovered, 1 = Discovered only, 2 = Discovered + fast travel.
; Dropdown action value 3 = Fast travel off (after applying, status snaps to 1).
Function Discover(int aiMarkerFormId, bool abAllowFastTravel) global
    ObjectReference marker = Game.GetForm(aiMarkerFormId) as ObjectReference
    if marker == None
        Debug.Notification("ModSmith: map marker not found")
        Return
    endif
    marker.Enable(false)
    marker.AddToMap(abAllowFastTravel)
    if abAllowFastTravel
        Debug.Notification("ModSmith: discovered + fast travel enabled")
    else
        Debug.Notification("ModSmith: discovered (no fast travel)")
    endif
EndFunction

Function ToggleFastTravel(int aiMarkerFormId) global
    ObjectReference marker = Game.GetForm(aiMarkerFormId) as ObjectReference
    if marker == None
        Debug.Notification("ModSmith: map marker not found")
        Return
    endif
    if marker.CanFastTravelToMarker()
        marker.EnableFastTravel(false)
        Debug.Notification("ModSmith: fast travel disabled")
    else
        marker.AddToMap(true)
        Debug.Notification("ModSmith: fast travel enabled")
    endif
EndFunction

Int Function LiveState(ObjectReference marker) global
    if marker == None || !marker.IsMapMarkerVisible()
        return 0
    elseif marker.CanFastTravelToMarker()
        return 2
    else
        return 1
    endif
EndFunction

String Function SettingIdFor(int aiMarkerFormId) global
    return "iState_" + aiMarkerFormId + ":Settlements"
EndFunction

Function SyncSetting(ObjectReference marker, int aiMarkerFormId) global
    MCM.SetModSettingInt("ModSmithSettlementTools", SettingIdFor(aiMarkerFormId), LiveState(marker))
EndFunction

; Dropdown action from ModSmith Settlement Tools MCM:
; 0 = no change (cannot reset discovery), 1 = Discovered only,
; 2 = Discovered + fast travel, 3 = Fast travel off.
Function SetSettlementState(int aiMarkerFormId, int aiState) global
    ObjectReference marker = Game.GetForm(aiMarkerFormId) as ObjectReference
    if marker == None
        Debug.Notification("ModSmith: map marker not found")
        Return
    endif
    if aiState == 0
        Debug.Notification("ModSmith: no change; undiscovered cannot be restored")
    elseif aiState == 1
        marker.Enable(false)
        marker.AddToMap(false)
        Debug.Notification("ModSmith: discovered only (no fast travel)")
    elseif aiState == 2
        marker.Enable(false)
        marker.AddToMap(true)
        Debug.Notification("ModSmith: discovered + fast travel")
    elseif aiState == 3
        marker.EnableFastTravel(false)
        Debug.Notification("ModSmith: fast travel disabled")
    else
        Debug.Notification("ModSmith: unknown settlement state")
    endif
    SyncSetting(marker, aiMarkerFormId)
    MCM.RefreshMenu()
EndFunction

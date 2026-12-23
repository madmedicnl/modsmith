Scriptname ModSmithSettlementTools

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

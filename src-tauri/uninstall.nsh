; Takes the schedule out of Windows with Pippa, but not when she is only being updated.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    ReadEnvStr $0 USERNAME
    nsExec::Exec 'schtasks /delete /tn "Pippa $0" /f'
    Pop $0
  ${EndIf}
!macroend

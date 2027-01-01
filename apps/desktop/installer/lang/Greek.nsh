; MuteScroll Desktop installer strings, Greek (lane L7 `package`).
; Tauri's own keys (tauri-bundler 2.13.1 languages/English.nsh) plus MSD keys.
; UTF-8 without BOM: tauri-bundler copies this file and adds the BOM makensis needs.
; Operator review of every Greek string is pending (D24).

LangString addOrReinstall ${LANG_GREEK} "Προσθήκη ή επανεγκατάσταση στοιχείων"
LangString alreadyInstalled ${LANG_GREEK} "Είναι ήδη εγκατεστημένο"
LangString alreadyInstalledLong ${LANG_GREEK} "Το ${PRODUCTNAME} ${VERSION} είναι ήδη εγκατεστημένο. Διάλεξε τι θέλεις να γίνει και πάτησε Επόμενο για να συνεχίσεις."
LangString appRunning ${LANG_GREEK} "Το {{product_name}} είναι ανοιχτό. Κλείσε το και δοκίμασε ξανά."
LangString noPermissionToCloseApp ${LANG_GREEK} "Δεν υπάρχουν τα δικαιώματα για να κλείσει το {{product_name}}. Κλείσε το και δοκίμασε ξανά."
LangString appRunningOkKill ${LANG_GREEK} "Το {{product_name}} είναι ανοιχτό.$\nΠάτησε OK για να κλείσει."
LangString chooseMaintenanceOption ${LANG_GREEK} "Διάλεξε την εργασία συντήρησης."
LangString chooseHowToInstall ${LANG_GREEK} "Διάλεξε πώς θέλεις να εγκατασταθεί το ${PRODUCTNAME}."
LangString createDesktop ${LANG_GREEK} "Συντόμευση στην επιφάνεια εργασίας"
LangString dontUninstall ${LANG_GREEK} "Να μη γίνει απεγκατάσταση"
LangString dontUninstallDowngrade ${LANG_GREEK} "Να μη γίνει απεγκατάσταση (αυτό το πρόγραμμα εγκατάστασης δεν κάνει υποβάθμιση χωρίς απεγκατάσταση)"
LangString failedToKillApp ${LANG_GREEK} "Το {{product_name}} δεν έκλεισε. Κλείσε το και δοκίμασε ξανά."
LangString installingWebview2 ${LANG_GREEK} "Εγκατάσταση του WebView2..."
LangString newerVersionInstalled ${LANG_GREEK} "Υπάρχει ήδη νεότερη έκδοση του ${PRODUCTNAME}. Δεν προτείνεται να εγκαταστήσεις παλαιότερη έκδοση. Αν τη χρειάζεσαι, απεγκατάστησε πρώτα την τρέχουσα. Διάλεξε τι θέλεις να γίνει και πάτησε Επόμενο για να συνεχίσεις."
LangString older ${LANG_GREEK} "παλαιότερη"
LangString olderOrUnknownVersionInstalled ${LANG_GREEK} "Στον υπολογιστή υπάρχει $ExistingVersionKind έκδοση του ${PRODUCTNAME}. Προτείνεται να την απεγκαταστήσεις πριν από την εγκατάσταση. Διάλεξε τι θέλεις να γίνει και πάτησε Επόμενο για να συνεχίσεις."
LangString silentDowngrades ${LANG_GREEK} "Αυτό το πρόγραμμα εγκατάστασης δεν κάνει υποβάθμιση, οπότε η αθόρυβη εγκατάσταση σταματά. Χρησιμοποίησε το κανονικό πρόγραμμα εγκατάστασης.$\n"
LangString unableToUninstall ${LANG_GREEK} "Η απεγκατάσταση δεν έγινε."
LangString uninstallApp ${LANG_GREEK} "Απεγκατάσταση του ${PRODUCTNAME}"
LangString uninstallBeforeInstalling ${LANG_GREEK} "Απεγκατάσταση πριν από την εγκατάσταση"
LangString unknown ${LANG_GREEK} "άγνωστη"
LangString webview2AbortError ${LANG_GREEK} "Η εγκατάσταση του WebView2 απέτυχε. Η εφαρμογή δεν λειτουργεί χωρίς αυτό. Ξεκίνα ξανά το πρόγραμμα εγκατάστασης."
LangString webview2DownloadError ${LANG_GREEK} "Σφάλμα: η λήψη του WebView2 απέτυχε - $Webview2DownloadResult"
LangString webview2DownloadSuccess ${LANG_GREEK} "Η λήψη του WebView2 ολοκληρώθηκε"
LangString webview2Downloading ${LANG_GREEK} "Λήψη του WebView2..."
LangString webview2InstallError ${LANG_GREEK} "Σφάλμα: η εγκατάσταση του WebView2 απέτυχε με κωδικό $Webview2InstallExitCode"
LangString webview2InstallSuccess ${LANG_GREEK} "Το WebView2 εγκαταστάθηκε"
LangString deleteAppData ${LANG_GREEK} "Διαγραφή και των βιβλιοθηκών και των μοντέλων μου ($MsdDataSize)"

; MSD keys
LangString msdNeeds64Bit ${LANG_GREEK} "Το MuteScroll Desktop χρειάζεται Windows 64-bit. Δες το https://mutescroll.xyz/desktop"
LangString msdElevated ${LANG_GREEK} "Το πρόγραμμα εγκατάστασης τρέχει ως διαχειριστής. Το MuteScroll Desktop εγκαθίσταται για έναν χρήστη των Windows, οπότε μπορεί να καταλήξει στο προφίλ του διαχειριστή.$\n$\nΝα ξεκινήσει ξανά με τον δικό σου λογαριασμό; (προτείνεται)"
LangString msdDiskFull ${LANG_GREEK} "Το MuteScroll Desktop χρειάζεται τουλάχιστον 300 MB ελεύθερα σε αυτόν τον δίσκο. Ελευθέρωσε χώρο και ξεκίνα ξανά την εγκατάσταση."
; hooks.nsh deletes this shortcut by its name in every language.
!define MSD_SAFEMODE_EL "MuteScroll Desktop (ασφαλής λειτουργία)"
LangString msdSafeModeShortcut ${LANG_GREEK} "${MSD_SAFEMODE_EL}"
LangString msdUnregisterAssistants ${LANG_GREEK} "Αφαίρεση του MuteScroll Desktop από τους βοηθούς σου"
LangString msdAppRunning ${LANG_GREEK} "Το MuteScroll Desktop είναι ανοιχτό. Πάτησε OK για να κλείσει και να συνεχίσεις."
LangString msdDecimalSep ${LANG_GREEK} ","

// Diagnostics harness for isolated tests. Outside the shipped frontend directory.
import {createStartupFlight} from "../../apps/kaspa-gateway-desktop/frontend/src/tabs/settings/startup-flight.js";
const tr=(k)=>{const fallback=RC21_TEXT[k]?.[0]??k;const ar=typeof document!=="undefined"&&document.documentElement?.lang==="ar";return typeof window.kgwT==="function"?window.kgwT("rc21Startup."+k,ar?(RC21_TEXT[k]?.[1]??fallback):fallback):(ar?(RC21_TEXT[k]?.[1]??fallback):fallback);};
const RC21_TEXT={"tab":["Startup","\u0628\u062f\u0621 \u0627\u0644\u062a\u0634\u063a\u064a\u0644"],"heading":["Automatic Startup","\u0627\u0644\u062a\u0634\u063a\u064a\u0644 \u0627\u0644\u062a\u0644\u0642\u0627\u0626\u064a"],"draftHelp":["Test-only draft preferences. Saving them does not start any runtime.","\u062a\u0641\u0636\u064a\u0644\u0627\u062a \u062a\u062c\u0631\u064a\u0628\u064a\u0629 \u0641\u0642\u0637. \u062d\u0641\u0638 \u0627\u0644\u0645\u0633\u0648\u062f\u0629 \u0644\u0627 \u064a\u0634\u063a\u0651\u0644 \u0623\u064a \u0645\u0643\u0648\u0651\u0646."],"host":["Host","\u0627\u0644\u062c\u0647\u0627\u0632"],"loginTitle":["Windows GUI sign-in (isolated QA)","\u0628\u062f\u0621 \u0627\u0644\u0648\u0627\u062c\u0647\u0629 \u0639\u0646\u062f \u062a\u0633\u062c\u064a\u0644 \u0627\u0644\u062f\u062e\u0648\u0644 (\u0627\u062e\u062a\u0628\u0627\u0631 \u0645\u0639\u0632\u0648\u0644)"],"loginHelp":["Explicit GUI-only sign-in. Nodes, bridges and miners are not started.","\u0628\u062f\u0621 \u0627\u0644\u0648\u0627\u062c\u0647\u0629 \u0641\u0642\u0637 \u0628\u0639\u062f \u0645\u0648\u0627\u0641\u0642\u0629 \u0635\u0631\u064a\u062d\u0629. \u0644\u0627 \u064a\u0634\u063a\u0651\u0644 \u0627\u0644\u0639\u0642\u062f \u0623\u0648 \u0627\u0644\u062c\u0633\u0648\u0631 \u0623\u0648 \u0627\u0644\u0645\u0639\u062f\u0651\u0646\u0627\u062a."],"loginEnable":["Enable Windows GUI sign-in","\u062a\u0641\u0639\u064a\u0644 \u0628\u062f\u0621 \u0627\u0644\u0648\u0627\u062c\u0647\u0629 \u0645\u0639 Windows"],"loginDisable":["Disable Windows GUI sign-in","\u062a\u0639\u0637\u064a\u0644 \u0628\u062f\u0621 \u0627\u0644\u0648\u0627\u062c\u0647\u0629 \u0645\u0639 Windows"],"loginRefresh":["Refresh login state","\u062a\u062d\u062f\u064a\u062b \u062d\u0627\u0644\u0629 \u0628\u062f\u0621 \u0627\u0644\u0648\u0627\u062c\u0647\u0629"],"loginChecking":["Checking Windows registration\u2026","\u062c\u0627\u0631\u064d \u0627\u0644\u062a\u062d\u0642\u0642 \u0645\u0646 \u062a\u0633\u062c\u064a\u0644 \u0628\u062f\u0621 \u0627\u0644\u062a\u0634\u063a\u064a\u0644 \u0641\u064a Windows\u2026"],"draftGui":["Launch at sign-in (draft)","\u0628\u062f\u0621 \u0627\u0644\u0648\u0627\u062c\u0647\u0629 \u0639\u0646\u062f \u062a\u0633\u062c\u064a\u0644 \u0627\u0644\u062f\u062e\u0648\u0644 (\u0645\u0633\u0648\u062f\u0629)"],"nodes":["Nodes","\u0627\u0644\u0639\u0642\u062f"],"mainnet":["Mainnet","\u0627\u0644\u0634\u0628\u0643\u0629 \u0627\u0644\u0631\u0626\u064a\u0633\u064a\u0629"],"testnet10":["Testnet 10","\u0634\u0628\u0643\u0629 \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631 10"],"mainRetry":["Mainnet recovery","\u0627\u0633\u062a\u0639\u0627\u062f\u0629 \u062a\u0634\u063a\u064a\u0644 \u0627\u0644\u0634\u0628\u0643\u0629 \u0627\u0644\u0631\u0626\u064a\u0633\u064a\u0629"],"testRetry":["Testnet 10 recovery","\u0627\u0633\u062a\u0639\u0627\u062f\u0629 \u062a\u0634\u063a\u064a\u0644 \u0634\u0628\u0643\u0629 \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631 10"],"bridgePrefs":["Bridge preferences","\u062a\u0641\u0636\u064a\u0644\u0627\u062a \u0627\u0644\u062c\u0633\u0648\u0631"],"bridgeHelp":["Draft identifiers; actual bridge identity is not yet verified.","\u0645\u0639\u0631\u0651\u0641\u0627\u062a \u0641\u064a \u0627\u0644\u0645\u0633\u0648\u062f\u0629\u061b \u0644\u0645 \u062a\u064f\u0639\u062a\u0645\u062f \u0647\u0648\u064a\u0629 \u0627\u0644\u062c\u0633\u0648\u0631 \u0627\u0644\u0641\u0639\u0644\u064a\u0629 \u0628\u0639\u062f."],"addBridge":["Add bridge preference","\u0625\u0636\u0627\u0641\u0629 \u062a\u0641\u0636\u064a\u0644 \u062c\u0633\u0631"],"reload":["Reload","\u0625\u0639\u0627\u062f\u0629 \u0627\u0644\u062a\u062d\u0645\u064a\u0644"],"saveDraft":["Save draft","\u062d\u0641\u0638 \u0627\u0644\u0645\u0633\u0648\u062f\u0629"],"disableDraft":["Disable draft","\u062a\u0639\u0637\u064a\u0644 \u0627\u0644\u0645\u0633\u0648\u062f\u0629"],"qaTitle":["Isolated QA services","\u062e\u062f\u0645\u0627\u062a \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631 \u0627\u0644\u0645\u0639\u0632\u0648\u0644\u0629"],"qaHelp":["Manual QA controls only. Production activation remains on hold.","\u062a\u062d\u0643\u0645 \u064a\u062f\u0648\u064a \u0628\u062e\u062f\u0645\u0627\u062a \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631 \u0641\u0642\u0637. \u0627\u0644\u062a\u0641\u0639\u064a\u0644 \u0627\u0644\u0625\u0646\u062a\u0627\u062c\u064a \u0645\u0627 \u0632\u0627\u0644 \u0645\u0639\u0644\u0651\u0642\u064b\u0627."],"qaRefresh":["Refresh QA services","\u062a\u062d\u062f\u064a\u062b \u062d\u0627\u0644\u0629 \u062e\u062f\u0645\u0627\u062a \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631"],"osTitle":["Windows and runtime status (read-only)","\u062d\u0627\u0644\u0629 Windows \u0648\u0645\u0643\u0648\u0646\u0627\u062a \u0627\u0644\u062a\u0634\u063a\u064a\u0644 (\u0644\u0644\u0642\u0631\u0627\u0621\u0629 \u0641\u0642\u0637)"],"osRefresh":["Refresh actual status","\u062a\u062d\u062f\u064a\u062b \u0627\u0644\u062d\u0627\u0644\u0629 \u0627\u0644\u0641\u0639\u0644\u064a\u0629"],"notObserved":["Not observed","\u0644\u0645 \u062a\u064f\u0641\u062d\u0635 \u0627\u0644\u062d\u0627\u0644\u0629 \u0628\u0639\u062f"],"notLoaded":["Not loaded","\u0644\u0645 \u062a\u064f\u062d\u0645\u0651\u0644 \u0628\u0639\u062f"],"bridgeId":["Identifier","\u0627\u0644\u0645\u0639\u0631\u0651\u0641"],"network":["Network","\u0627\u0644\u0634\u0628\u0643\u0629"],"mode":["Mode","\u0627\u0644\u0646\u0645\u0637"],"external":["External","\u062e\u0627\u0631\u062c\u064a"],"inprocess":["In-process","\u0645\u062f\u0645\u062c \u062f\u0627\u062e\u0644 \u0627\u0644\u0639\u0645\u0644\u064a\u0629"],"enable":["Enable","\u062a\u0641\u0639\u064a\u0644"],"retry":["Retry after failure","\u0625\u0639\u0627\u062f\u0629 \u0627\u0644\u0645\u062d\u0627\u0648\u0644\u0629 \u0628\u0639\u062f \u0627\u0644\u0641\u0634\u0644"],"remove":["Remove","\u062d\u0630\u0641"],"checking":["Checking\u2026","\u062c\u0627\u0631\u064d \u0627\u0644\u062a\u062d\u0642\u0642\u2026"],"draftVerified":["Draft verified; automatic activation unavailable.","\u062a\u0645 \u0627\u0644\u062a\u062d\u0642\u0642 \u0645\u0646 \u0627\u0644\u0645\u0633\u0648\u062f\u0629\u061b \u0627\u0644\u062a\u0641\u0639\u064a\u0644 \u0627\u0644\u062a\u0644\u0642\u0627\u0626\u064a \u063a\u064a\u0631 \u0645\u062a\u0627\u062d."],"draftError":["Draft operation failed. See technical details.","\u062a\u0639\u0630\u0651\u0631 \u062a\u0646\u0641\u064a\u0630 \u0639\u0645\u0644\u064a\u0629 \u0627\u0644\u0645\u0633\u0648\u062f\u0629. \u0631\u0627\u062c\u0639 \u0627\u0644\u062a\u0641\u0627\u0635\u064a\u0644 \u0627\u0644\u062a\u0642\u0646\u064a\u0629."],"windowsLogin":["Windows GUI sign-in","\u0628\u062f\u0621 \u0648\u0627\u062c\u0647\u0629 Windows"],"active":["Active","\u0646\u0634\u0637"],"yes":["Yes","\u0646\u0639\u0645"],"no":["No","\u0644\u0627"],"unknown":["Unknown","\u063a\u064a\u0631 \u0645\u0639\u0631\u0648\u0641"],"enabled":["Enabled","\u0645\u0641\u0639\u0651\u0644"],"disabled":["Disabled","\u0645\u0639\u0637\u0651\u0644"],"conflict":["Conflict","\u062a\u0639\u0627\u0631\u0636"],"unavailable":["Unavailable","\u063a\u064a\u0631 \u0645\u062a\u0627\u062d"],"missing":["Not installed","\u063a\u064a\u0631 \u0645\u062b\u0628\u0651\u062a"],"stopped":["Stopped","\u0645\u062a\u0648\u0642\u0641"],"running":["Running","\u064a\u0639\u0645\u0644"],"startPending":["Starting","\u062c\u0627\u0631\u064d \u0627\u0644\u062a\u0634\u063a\u064a\u0644"],"stopPending":["Stopping","\u062c\u0627\u0631\u064d \u0627\u0644\u0625\u064a\u0642\u0627\u0641"],"paused":["Paused","\u0645\u062a\u0648\u0642\u0641 \u0645\u0624\u0642\u062a\u064b\u0627"],"pausePending":["Pausing","\u062c\u0627\u0631\u064d \u0627\u0644\u062a\u0639\u0644\u064a\u0642"],"continuePending":["Resuming","\u062c\u0627\u0631\u064d \u0627\u0644\u0627\u0633\u062a\u0626\u0646\u0627\u0641"],"loginActive":["Registered and active for GUI only.","\u0645\u0633\u062c\u0651\u0644 \u0648\u0645\u0641\u0639\u0651\u0644 \u0644\u0644\u0648\u0627\u062c\u0647\u0629 \u0641\u0642\u0637."],"loginDisabled":["GUI sign-in is disabled.","\u0628\u062f\u0621 \u0627\u0644\u0648\u0627\u062c\u0647\u0629 \u0639\u0646\u062f \u062a\u0633\u062c\u064a\u0644 \u0627\u0644\u062f\u062e\u0648\u0644 \u0645\u0639\u0637\u0651\u0644."],"loginConflict":["Different registration; left unchanged.","\u062a\u0633\u062c\u064a\u0644 \u0645\u062e\u062a\u0644\u0641\u061b \u062a\u064f\u0631\u0643 \u062f\u0648\u0646 \u062a\u063a\u064a\u064a\u0631."],"loginMismatch":["Registration and approval mismatch; launch held.","\u0627\u0644\u062a\u0633\u062c\u064a\u0644 \u0644\u0627 \u064a\u0637\u0627\u0628\u0642 \u0627\u0644\u0627\u0639\u062a\u0645\u0627\u062f\u061b \u0628\u062f\u0621 \u0627\u0644\u062a\u0634\u063a\u064a\u0644 \u0645\u0639\u0644\u0651\u0642."],"loginUnavailable":["Isolated QA installation is required.","\u064a\u0644\u0632\u0645 \u062a\u062b\u0628\u064a\u062a \u0646\u0633\u062e\u0629 \u0627\u062e\u062a\u0628\u0627\u0631 \u0645\u0639\u0632\u0648\u0644\u0629 \u0648\u0645\u0639\u062a\u0645\u062f\u0629."],"loginError":["State unknown. Refresh before another change.","\u0627\u0644\u062d\u0627\u0644\u0629 \u063a\u064a\u0631 \u0645\u0639\u0631\u0648\u0641\u0629. \u062d\u062f\u0651\u062b\u0647\u0627 \u0642\u0628\u0644 \u0625\u062c\u0631\u0627\u0621 \u062a\u063a\u064a\u064a\u0631 \u0622\u062e\u0631."],"mainNode":["Mainnet node","\u0639\u0642\u062f\u0629 \u0627\u0644\u0634\u0628\u0643\u0629 \u0627\u0644\u0631\u0626\u064a\u0633\u064a\u0629"],"testNode":["Testnet 10 node","\u0639\u0642\u062f\u0629 \u0634\u0628\u0643\u0629 \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631 10"],"mainBridge":["Mainnet external bridge","\u0627\u0644\u062c\u0633\u0631 \u0627\u0644\u062e\u0627\u0631\u062c\u064a \u0644\u0644\u0634\u0628\u0643\u0629 \u0627\u0644\u0631\u0626\u064a\u0633\u064a\u0629"],"testBridge":["Testnet 10 external bridge","\u0627\u0644\u062c\u0633\u0631 \u0627\u0644\u062e\u0627\u0631\u062c\u064a \u0644\u0634\u0628\u0643\u0629 \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631 10"],"bindingOk":["Verified binding","\u0627\u0644\u0631\u0628\u0637 \u0645\u0648\u062b\u0651\u0642"],"bindingHeld":["Binding unavailable","\u0627\u0644\u0631\u0628\u0637 \u063a\u064a\u0631 \u0645\u062a\u0627\u062d"],"parentPid":["Parent PID","\u0645\u0639\u0631\u0651\u0641 \u0639\u0645\u0644\u064a\u0629 \u0627\u0644\u062e\u062f\u0645\u0629"],"workerPid":["Worker PID","\u0645\u0639\u0631\u0651\u0641 \u0639\u0645\u0644\u064a\u0629 \u0627\u0644\u0639\u0627\u0645\u0644"],"startQa":["Start QA","\u062a\u0634\u063a\u064a\u0644 \u0627\u062e\u062a\u0628\u0627\u0631\u064a"],"stopQa":["Graceful stop","\u0625\u064a\u0642\u0627\u0641 \u0622\u0645\u0646"],"checkingServices":["Checking Windows service state\u2026","\u062c\u0627\u0631\u064d \u0627\u0644\u062a\u062d\u0642\u0642 \u0645\u0646 \u062d\u0627\u0644\u0629 \u062e\u062f\u0645\u0627\u062a Windows\u2026"],"startRequested":["Start requested","\u0637\u064f\u0644\u0628 \u0627\u0644\u062a\u0634\u063a\u064a\u0644"],"stopRequested":["Stop requested","\u0637\u064f\u0644\u0628 \u0627\u0644\u0625\u064a\u0642\u0627\u0641"],"requestSubmitted":["Request submitted; see actual state above.","\u0623\u064f\u0631\u0633\u0644 \u0627\u0644\u0637\u0644\u0628\u061b \u0631\u0627\u062c\u0639 \u0627\u0644\u062d\u0627\u0644\u0629 \u0627\u0644\u0641\u0639\u0644\u064a\u0629 \u0623\u0639\u0644\u0627\u0647."],"servicesRefreshed":["Service status refreshed. Production activation is held.","\u062a\u0645 \u062a\u062d\u062f\u064a\u062b \u062d\u0627\u0644\u0629 \u0627\u0644\u062e\u062f\u0645\u0627\u062a. \u0627\u0644\u062a\u0641\u0639\u064a\u0644 \u0627\u0644\u0625\u0646\u062a\u0627\u062c\u064a \u0645\u0639\u0644\u0651\u0642."],"servicesError":["State unknown or action refused. See technical details.","\u0627\u0644\u062d\u0627\u0644\u0629 \u063a\u064a\u0631 \u0645\u0639\u0631\u0648\u0641\u0629 \u0623\u0648 \u0631\u064f\u0641\u0636 \u0627\u0644\u0625\u062c\u0631\u0627\u0621. \u0631\u0627\u062c\u0639 \u0627\u0644\u062a\u0641\u0627\u0635\u064a\u0644 \u0627\u0644\u062a\u0642\u0646\u064a\u0629."],"serviceMissing":["Isolated QA service is not installed; no action available.","\u062e\u062f\u0645\u0629 \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631 \u0627\u0644\u0645\u0639\u0632\u0648\u0644\u0629 \u063a\u064a\u0631 \u0645\u062b\u0628\u0651\u062a\u0629\u061b \u0644\u0627 \u062a\u062a\u0648\u0641\u0631 \u0625\u062c\u0631\u0627\u0621\u0627\u062a."],"startAvailable":["Qualified manual QA start available.","\u0627\u0644\u062a\u0634\u063a\u064a\u0644 \u0627\u0644\u064a\u062f\u0648\u064a \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631\u064a \u0645\u062a\u0627\u062d \u0628\u0639\u062f \u0627\u0644\u062a\u062d\u0642\u0642."],"stopAvailable":["Verified QA owner; graceful stop available.","\u062a\u0645 \u0627\u0644\u062a\u062d\u0642\u0642 \u0645\u0646 \u0645\u0627\u0644\u0643 \u0627\u0644\u062e\u062f\u0645\u0629\u061b \u0627\u0644\u0625\u064a\u0642\u0627\u0641 \u0627\u0644\u0622\u0645\u0646 \u0645\u062a\u0627\u062d."],"transition":["Service transitioning or unverified; controls held.","\u0627\u0644\u062e\u062f\u0645\u0629 \u0641\u064a \u062d\u0627\u0644\u0629 \u0627\u0646\u062a\u0642\u0627\u0644\u064a\u0629 \u0623\u0648 \u063a\u064a\u0631 \u0645\u0648\u062b\u0651\u0642\u0629\u061b \u0627\u0644\u062a\u062d\u0643\u0645 \u0645\u0639\u0644\u0651\u0642."],"dependent":["Stop the verified dependent bridge first.","\u0623\u0648\u0642\u0641 \u0627\u0644\u062c\u0633\u0631 \u0627\u0644\u062a\u0627\u0628\u0639 \u0627\u0644\u0645\u0648\u062b\u0651\u0642 \u0623\u0648\u0644\u064b\u0627."],"dependentNode":["The dependent QA node is not running.","\u0627\u0644\u0639\u0642\u062f\u0629 \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631\u064a\u0629 \u0627\u0644\u062a\u0627\u0628\u0639\u0629 \u0644\u0627 \u062a\u0639\u0645\u0644."],"unsynced":["Node synchronization is not complete; bridge held.","\u0645\u0632\u0627\u0645\u0646\u0629 \u0627\u0644\u0639\u0642\u062f\u0629 \u063a\u064a\u0631 \u0645\u0643\u062a\u0645\u0644\u0629\u061b \u062a\u0634\u063a\u064a\u0644 \u0627\u0644\u062c\u0633\u0631 \u0645\u0639\u0644\u0651\u0642."],"ownerUnverified":["Service owner or listener could not be verified.","\u062a\u0639\u0630\u0651\u0631 \u0627\u0644\u062a\u062d\u0642\u0642 \u0645\u0646 \u0645\u0627\u0644\u0643 \u0627\u0644\u062e\u062f\u0645\u0629 \u0623\u0648 \u0645\u0646\u0641\u0630 \u0627\u0644\u0627\u0633\u062a\u0645\u0627\u0639."],"bindingInvalid":["Installed service approval or binding could not be verified.","\u062a\u0639\u0630\u0651\u0631 \u0627\u0644\u062a\u062d\u0642\u0642 \u0645\u0646 \u0627\u0639\u062a\u0645\u0627\u062f \u0627\u0644\u062e\u062f\u0645\u0629 \u0627\u0644\u0645\u062b\u0628\u0651\u062a\u0629 \u0623\u0648 \u0631\u0628\u0637\u0647\u0627."],"accessDenied":["Insufficient Windows service permissions.","\u0635\u0644\u0627\u062d\u064a\u0627\u062a \u0627\u0644\u062a\u062d\u0643\u0645 \u0628\u062e\u062f\u0645\u0629 Windows \u063a\u064a\u0631 \u0643\u0627\u0641\u064a\u0629."],"portUnavailable":["Required local port is unavailable.","\u0645\u0646\u0641\u0630 \u0627\u0644\u0627\u062a\u0635\u0627\u0644 \u0627\u0644\u0645\u062d\u0644\u064a \u0627\u0644\u0645\u0637\u0644\u0648\u0628 \u063a\u064a\u0631 \u0645\u062a\u0627\u062d."],"technical":["Technical details (original)","\u0627\u0644\u062a\u0641\u0627\u0635\u064a\u0644 \u0627\u0644\u062a\u0642\u0646\u064a\u0629 (\u0627\u0644\u0646\u0635 \u0627\u0644\u0623\u0635\u0644\u064a)"],"checkingOs":["Checking Windows and owned runtime\u2026","\u062c\u0627\u0631\u064d \u0641\u062d\u0635 Windows \u0648\u0645\u0643\u0648\u0646\u0627\u062a \u0627\u0644\u062a\u0634\u063a\u064a\u0644 \u0627\u0644\u0645\u0645\u0644\u0648\u0643\u0629\u2026"],"osError":["Observation failed; state unknown.","\u062a\u0639\u0630\u0651\u0631 \u0627\u0644\u0641\u062d\u0635\u061b \u0627\u0644\u062d\u0627\u0644\u0629 \u063a\u064a\u0631 \u0645\u0639\u0631\u0648\u0641\u0629."],"osScope":["Read-only scope: production services and this GUI's owned workers. External nodes are not assumed stopped.","\u0646\u0637\u0627\u0642 \u0627\u0644\u0642\u0631\u0627\u0621\u0629: \u0627\u0644\u062e\u062f\u0645\u0627\u062a \u0627\u0644\u0625\u0646\u062a\u0627\u062c\u064a\u0629 \u0648\u0627\u0644\u0639\u0648\u0627\u0645\u0644 \u0627\u0644\u0645\u0645\u0644\u0648\u0643\u0629 \u0644\u0647\u0630\u0647 \u0627\u0644\u0648\u0627\u062c\u0647\u0629. \u0644\u0627 \u064a\u064f\u0641\u062a\u0631\u0636 \u062a\u0648\u0642\u0641 \u0627\u0644\u0639\u0642\u062f \u0627\u0644\u062e\u0627\u0631\u062c\u064a\u0629."],"nodeRole":["Node","\u0639\u0642\u062f\u0629"],"bridgeRole":["Bridge","\u062c\u0633\u0631"],"notOwned":["No running worker verified for this GUI.","\u0644\u0645 \u064a\u064f\u062a\u062d\u0642\u0642 \u0645\u0646 \u0639\u0627\u0645\u0644 \u0646\u0634\u0637 \u0645\u0645\u0644\u0648\u0643 \u0644\u0647\u0630\u0647 \u0627\u0644\u0648\u0627\u062c\u0647\u0629."],"observedRunning":["Owned worker reported running.","\u0627\u0644\u0639\u0627\u0645\u0644 \u0627\u0644\u0645\u0645\u0644\u0648\u0643 \u0644\u0644\u0648\u0627\u062c\u0647\u0629 \u064a\u0639\u0645\u0644 \u0628\u062d\u0633\u0628 \u0627\u0644\u0641\u062d\u0635."],"osConflict":["Existing registration belongs to another executable; unchanged.","\u0627\u0644\u062a\u0633\u062c\u064a\u0644 \u0627\u0644\u062d\u0627\u0644\u064a \u064a\u062e\u0635 \u0645\u0644\u0641\u064b\u0627 \u062a\u0646\u0641\u064a\u0630\u064a\u064b\u0627 \u0622\u062e\u0631\u061b \u062a\u064f\u0631\u0643 \u062f\u0648\u0646 \u062a\u063a\u064a\u064a\u0631."],"exitCode":["Windows exit code","\u0631\u0645\u0632 \u062e\u0631\u0648\u062c Windows"],"osLogin":["Windows sign-in","\u0628\u062f\u0621 Windows"]};
RC21_TEXT.observationTimedOut=["Observation timed out. Status is unknown. Refresh when the current read finishes.","\u0627\u0646\u062a\u0647\u062a \u0645\u0647\u0644\u0629 \u0627\u0644\u0642\u0631\u0627\u0621\u0629. \u0627\u0644\u062d\u0627\u0644\u0629 \u063a\u064a\u0631 \u0645\u0639\u0631\u0648\u0641\u0629. \u062d\u062f\u0651\u062b \u0628\u0639\u062f \u0627\u0643\u062a\u0645\u0627\u0644 \u0627\u0644\u0642\u0631\u0627\u0621\u0629."];
const stateKey=s=>({UNKNOWN:"unknown",ENABLED:"enabled",DISABLED:"disabled",CONFLICT:"conflict",UNAVAILABLE:"unavailable",NOT_INSTALLED:"missing",STOPPED:"stopped",RUNNING:"running",START_PENDING:"startPending",STOP_PENDING:"stopPending",PAUSED:"paused",PAUSE_PENDING:"pausePending",CONTINUE_PENDING:"continuePending"})[s]||"unknown";
const setDynamic=(e,text,raw="")=>{if(!e)return;if(e.dataset){delete e.dataset.i18n;e.dataset.kgwNoI18n="true";}if(e.textContent!==text)e.textContent=text;e.title=raw?tr("technical")+": "+raw:"";};
const onLocale=fn=>{if(typeof window.addEventListener==="function")window.addEventListener("kgw:language-applied",fn);};
// Real read-only Windows/RC20 ownership evidence; never dispatch a worker.
const el = id => document.getElementById(id);
let lastReport=null,osMessage="notObserved";
function showOs(key){lastReport=null;osMessage=key;setDynamic(el("kgwStartupOsEvidence"),tr(key));}
// Only the fixed read-only inventory can determine the visible labels.
const services=new Set(["Mainnet","Testnet10","MainnetBridge","Testnet10Bridge"].map(n=>"KaspaGatewayRC21."+n));
const workers=new Set(["mainnet:node","mainnet:bridge","testnet10:node","testnet10:bridge"]);
const loginStates=new Set(["ENABLED","DISABLED","CONFLICT","UNKNOWN"]);
const serviceStates=new Set(["NOT_INSTALLED","STOPPED","START_PENDING","STOP_PENDING","RUNNING","CONTINUE_PENDING","PAUSE_PENDING","PAUSED","UNKNOWN"]);
const pidStates=new Set(["RUNNING","CONTINUE_PENDING","PAUSE_PENDING","PAUSED"]);
function requireEvidence(condition){
  if(!condition)throw Error("Invalid startup observation");
}
function checkedReport(report){
  requireEvidence(report?.activation_available===false&&report.service_dispatch_available===false);
  requireEvidence(typeof report.host==="string"&&report.host.trim()&&report.host.length<=255&&!/[\u0000-\u001f\u007f]/.test(report.host));
  requireEvidence(loginStates.has(report.login?.state)&&report.login.pid==null);
  requireEvidence(Array.isArray(report.services)&&report.services.length===services.size);
  requireEvidence(Array.isArray(report.runtime)&&report.runtime.length===workers.size);
  const remainingServices=new Set(services), remainingWorkers=new Set(workers);
  const observed=report.services.map(s=>{
    requireEvidence(remainingServices.delete(s?.name)&&serviceStates.has(s.state));
    requireEvidence(s.pid==null||(pidStates.has(s.state)&&Number.isInteger(s.pid)&&s.pid>0&&s.pid<=0xffffffff));
    const detail=typeof s.detail==="string"&&/^Windows exit code \d{1,10}$/.test(s.detail)?s.detail:null;
    return {name:s.name,state:s.state,pid:s.pid??null,detail};
  });
  const runtime=report.runtime.map(r=>{
    requireEvidence(typeof r?.network==="string"&&typeof r.role==="string"&&remainingWorkers.delete(r.network+":"+r.role));
    const known=r.owned_worker==="running=true"||r.owned_worker==="running=false";
    const unknown=r.owned_worker===null&&typeof r.observation_error==="string"&&r.observation_error.length>0;
    requireEvidence((known&&r.observation_error==null)||unknown);
    return {network:r.network,role:r.role,running:unknown?null:r.owned_worker==="running=true"};
  });
  return {host:report.host,login:{state:report.login.state},services:observed,runtime};
}
function render(report){
  const out=el("kgwStartupOsEvidence");
  if(!out)return;
  const state=(entry,name)=>name+": "+tr(stateKey(entry.state))+(entry.pid?" ("+tr("parentPid")+" "+entry.pid+")":"")+(entry.state==="CONFLICT"?" | "+tr("osConflict"):"")+(entry.detail?" | "+tr("exitCode")+" "+entry.detail.match(/\d+$/)[0]:"");
  const rows=[tr("host")+": "+report.host,state(report.login,tr("osLogin")),...report.services.map(s=>state(s,s.name))];
  for(const r of report.runtime){
    const key=r.running===null?"unknown":r.running?"observedRunning":"notOwned";
    rows.push(tr(r.network)+" / "+tr(r.role==="node"?"nodeRole":"bridgeRole")+": "+tr(key));
  }
  rows.push(tr("osScope"));
  setDynamic(out,rows.join("\n"),JSON.stringify(report,null,2));
  lastReport=report;
}

// Keep a single read in flight. A replacement panel must receive a fresh
// observation even if the previous native request resolves after remount.
let panel=null, generation=0;
function currentPanel(){
  return panel && panel===el("kgwStartupOsEvidence");
}
function updateRefreshButton(){
  const button=el("kgwStartupOsRefresh");
  if(button)button.disabled=!panel||flight.active();
}
onLocale(()=>{
  if(!currentPanel())return;
  if(lastReport)render(lastReport);
  else setDynamic(panel,tr(osMessage));
});
let readOwner=0;
const flight=createStartupFlight({
  invoke:()=>{
    const call=window.__TAURI__?.core?.invoke;
    if(typeof call!=="function")throw Error("Native IPC unavailable");
    return call("kgw_startup_os_evidence_v1");
  },
  onTimeout:()=>{if(currentPanel())showOs("observationTimedOut");},
  onSettled:()=>{
    if(readOwner!==generation&&currentPanel())refresh();
    else updateRefreshButton();
  }
});
function refresh(){
  if(flight.active()||!currentPanel())return;
  const owner=readOwner=generation;
  showOs("checkingOs");
  const started=flight.run(false,{},reply=>{
    if(owner===generation&&currentPanel())render(checkedReport(reply));
  },()=>{
    if(owner===generation&&currentPanel())showOs("osError");
  });
  if(!started)showOs("osError");
  updateRefreshButton();
}
document.addEventListener("click",event=>{
  const id=event.target?.closest?.("button")?.id;
  if(id==="kgwStartupOsRefresh"){event.preventDefault();void refresh();}
});
function mount(){
  const out=el("kgwStartupOsEvidence");
  if(panel===out){updateRefreshButton();return;}
  panel=out;
  generation++;
  lastReport=null;
  osMessage="notObserved";
  updateRefreshButton();
  if(!panel)return;
  panel.dataset.rc21EvidenceMounted="true";
  if(flight.active())showOs("checkingOs");
  else void refresh();
}
function changesEvidence(nodes){
  const selector="#kgwStartupOsEvidence,#kgwStartupOsRefresh";
  for(const node of nodes){
    if(node.nodeType!==1)continue;
    if(node.matches(selector)||(node.childElementCount&&node.querySelector(selector)))return true;
  }
  return false;
}
new MutationObserver(records=>{
  if(records.some(change=>changesEvidence(change.addedNodes)||changesEvidence(change.removedNodes)))mount();
}).observe(document.documentElement,{childList:true,subtree:true});
mount();

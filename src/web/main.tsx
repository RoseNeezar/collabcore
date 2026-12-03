import { ReactFlowProvider } from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./styles.css";

// Inside the native app the window has no title bar; the top bar makes room for the window controls.
if (navigator.userAgent.includes("Electron")) document.documentElement.classList.add("is-app");

createRoot(document.getElementById("root")!).render(
  <ReactFlowProvider>
    <App />
  </ReactFlowProvider>,
);

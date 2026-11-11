import React from "react";
import ReactDOM from "react-dom/client";
import "./App.css";
import { WebApp } from "./WebApp";
import { ErrorBoundary } from "./components/ErrorBoundary";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorBoundary>
      <WebApp />
    </ErrorBoundary>
  </React.StrictMode>,
);

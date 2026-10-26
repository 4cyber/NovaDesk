import React from "react";
import ReactDOM from "react-dom/client";
import "./App.css";
import { WebApp } from "./WebApp";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <WebApp />
  </React.StrictMode>,
);

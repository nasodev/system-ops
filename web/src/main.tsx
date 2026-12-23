import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { captureTokenFromHash } from "./api";
import { App } from "./App";
import "./index.css";

// 화면을 그리기 전에 주소의 #token=…을 읽어 두고 주소에서 지웁니다. 메뉴 해시(#projects 등)와 섞이지 않게 합니다.
captureTokenFromHash();

const root = document.getElementById("root");
if (!root) throw new Error("#root 요소가 없습니다");

// StrictMode: 개발 중에만 효과를 두 번 돌려 정리 함수의 실수를 찾게 해 줍니다. (빌드한 화면에는 영향이 없습니다)
createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);

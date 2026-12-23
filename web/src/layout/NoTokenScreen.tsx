import { NO_TOKEN_MESSAGE } from "../api";
import { Card, CardContent, CardHeader, CardTitle } from "../components/ui/card";

// 토큰이 없거나 틀렸을 때(401) 보이는 화면입니다. 메뉴는 보이지 않습니다.
export function NoTokenScreen() {
  return (
    <div className="flex min-h-dvh items-center justify-center p-4">
      <Card className="w-full max-w-sm">
        <CardHeader>
          <CardTitle>system-ops</CardTitle>
        </CardHeader>
        <CardContent className="space-y-2">
          <p role="alert">{NO_TOKEN_MESSAGE}</p>
          <p className="text-xs text-muted-foreground">
            system-ops ui를 켠 터미널에 <code>화면 주소:</code>로 시작하는 줄이 있습니다.
          </p>
        </CardContent>
      </Card>
    </div>
  );
}

#!/usr/bin/perl
# 끝-끝(e2e-fake-server.sh)의 가짜 조회입니다. 맥 쪽에서 돌고 바깥으로 나가는 요청은 하지 않습니다.
# 사용법: perl scripts/fake-server/fake-dates.pl <폴더> <포트를 적을 파일>
# 127.0.0.1의 빈 포트에서 듣고 그 포트를 둘째 인자의 파일에 적습니다(임시 이름에 쓰고 rename).
# GET /repos/anthropics/claude-code/releases(물음표 뒤는 버림)에는 <폴더>/releases.json을 200으로, 그 밖에는 404로 답합니다.
# 답할 때마다 <폴더>/requests.log에 한 줄을 적습니다. Authorization 머리가 있었으면 authorization yes, 없었으면 authorization no입니다. 머리의 값은 적지 않습니다.
# 끝내는 것은 e2e-fake-server.sh의 cleanup입니다(pid로).
use strict;
use warnings;
use IO::Socket::INET;

my ($dir, $port_file) = @ARGV;
die "사용법: fake-dates.pl <폴더> <포트를 적을 파일>\n" unless defined $port_file;
# 답을 쓰기 전에 끊은 연결이 이 프로세스를 끝내지 않게 합니다.
$SIG{PIPE} = 'IGNORE';
my $server = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 5, ReuseAddr => 1, Proto => 'tcp')
  or die "127.0.0.1에서 듣지 못했습니다: $!\n";
open(my $out, '>', "$port_file.tmp") or die "포트 파일을 쓰지 못했습니다: $!\n";
print {$out} $server->sockport, "\n";
close($out) or die "포트 파일을 쓰지 못했습니다: $!\n";
rename("$port_file.tmp", $port_file) or die "포트 파일을 옮기지 못했습니다: $!\n";

while (my $client = $server->accept) {
  # 요청 줄과 머리를 빈 줄까지 읽습니다.
  my $request = <$client>;
  my $authorization = 'no';
  while (my $header = <$client>) {
    last if $header =~ /^\r?\n\z/;
    $authorization = 'yes' if $header =~ /^authorization:/i;
  }
  my ($method, $path) = split ' ', (defined $request ? $request : '');
  $path = defined $path ? $path : '';
  $path =~ s/\?.*//s;
  my ($status, $type, $body) = ('404 Not Found', 'text/plain', "not found\n");
  if (defined $method && $method eq 'GET' && $path eq '/repos/anthropics/claude-code/releases'
    && open(my $in, '<:raw', "$dir/releases.json")) {
    local $/;
    ($status, $type, $body) = ('200 OK', 'application/json', scalar <$in>);
    close($in);
  }
  # 답보다 먼저 적어, 답을 받은 쪽이 읽을 때는 그 줄이 늘 있습니다. 적지 못하면 답하지 않고 끝냅니다. 요청 줄이 없는 연결은 요청이 아니라 적지 않습니다.
  if (defined $request) {
    open(my $log, '>>', "$dir/requests.log") or die "요청 기록을 쓰지 못했습니다: $!\n";
    print {$log} "authorization $authorization\n";
    close($log) or die "요청 기록을 쓰지 못했습니다: $!\n";
  }
  binmode($client);
  print {$client} "HTTP/1.1 $status\r\nContent-Type: $type\r\nContent-Length: " . length($body) . "\r\nConnection: close\r\n\r\n$body";
  close($client);
}

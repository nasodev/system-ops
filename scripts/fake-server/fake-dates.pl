#!/usr/bin/perl
# 끝-끝(e2e-fake-server.sh)의 가짜 조회입니다. 맥 쪽에서 돌고 바깥으로 나가는 요청은 하지 않습니다.
# 사용법: perl scripts/fake-server/fake-dates.pl <폴더> <포트를 적을 파일>
# 127.0.0.1의 빈 포트에서 듣고 그 포트를 둘째 인자의 파일에 적습니다(임시 이름에 쓰고 rename).
# GET /repos/anthropics/claude-code/releases(물음표 뒤는 버림)에는 <폴더>/releases.json을 200으로 답합니다.
# POST /v1/querybatch에는 몸의 버전마다 <폴더>/osv/<버전>.json의 글(없으면 {})을 물은 차례로 이어 200으로 답하고, 물은 버전을 <폴더>/osv-asked.log에 한 줄에 하나씩 적습니다.
# GET /v1/vulns/<번호>에는 <폴더>/osv/v-<번호>.json을 200으로 답합니다.
# GET /@<scope>%2F<이름>(scope가 붙은 npm 꾸러미의 문서)에는 <폴더>/npm/@<scope>%2F<이름>.json을 200으로 답하고, 물은 이름을 받은 글 그대로 <폴더>/npm-asked.log에 한 줄에 하나씩 적습니다(파일이 없어도 적음).
# 그 밖과 파일이 없는 것에는 404로 답합니다.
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

# 파일의 글을 그대로 읽습니다. 없으면 undef입니다.
sub slurp {
  my ($path) = @_;
  open(my $in, '<:raw', $path) or return undef;
  local $/;
  my $text = <$in>;
  close($in);
  return $text;
}

while (my $client = $server->accept) {
  # 요청 줄과 머리를 빈 줄까지 읽습니다.
  my $request = <$client>;
  my ($authorization, $length) = ('no', 0);
  while (my $header = <$client>) {
    last if $header =~ /^\r?\n\z/;
    $authorization = 'yes' if $header =~ /^authorization:/i;
    $length = $1 if $header =~ /^content-length:\s*(\d+)/i;
  }
  my $posted = '';
  read($client, $posted, $length) if $length > 0;
  my ($method, $path) = split ' ', (defined $request ? $request : '');
  $path = defined $path ? $path : '';
  $path =~ s/\?.*//s;
  my ($status, $type, $body) = ('404 Not Found', 'text/plain', "not found\n");
  $method = defined $method ? $method : '';
  my $found;
  if ($method eq 'GET' && $path eq '/repos/anthropics/claude-code/releases') {
    $found = slurp("$dir/releases.json");
  } elsif ($method eq 'GET' && $path =~ m{^/v1/vulns/([A-Za-z0-9-]+)\z}) {
    $found = slurp("$dir/osv/v-$1.json");
  } elsif ($method eq 'POST' && $path eq '/v1/querybatch') {
    # 버전은 숫자.숫자.숫자만 뽑습니다. 그 밖의 꼴을 물으면 답의 수가 모자라 맥 실행 파일이 읽지 못한 것으로 칩니다.
    my @versions = $posted =~ /"version":"(\d+\.\d+\.\d+)"/g;
    # 아래의 요청 기록과 같이 답보다 먼저 적습니다.
    open(my $asked, '>>', "$dir/osv-asked.log") or die "물은 버전의 기록을 쓰지 못했습니다: $!\n";
    print {$asked} "$_\n" for @versions;
    close($asked) or die "물은 버전의 기록을 쓰지 못했습니다: $!\n";
    my @results = map { my $one = slurp("$dir/osv/$_.json"); defined $one ? $one : '{}' } @versions;
    $found = '{"results":[' . join(',', @results) . ']}';
  } elsif ($method eq 'GET' && $path =~ m{^/(\@[a-z0-9._-]+%2F[a-z0-9._-]+)\z}) {
    # scope가 붙은 npm 꾸러미의 문서입니다. 파일이 없어도(404) 물은 이름은 적습니다.
    my $name = $1;
    open(my $asked, '>>', "$dir/npm-asked.log") or die "물은 꾸러미의 기록을 쓰지 못했습니다: $!\n";
    print {$asked} "$name\n";
    close($asked) or die "물은 꾸러미의 기록을 쓰지 못했습니다: $!\n";
    $found = slurp("$dir/npm/$name.json");
  }
  ($status, $type, $body) = ('200 OK', 'application/json', $found) if defined $found;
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

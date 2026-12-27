# bead: a redirect to another port of the mirror's host doesn't get the mirror's login (the
# url's, or .netrc's): another port is another server, as curl has it since 7.83
# (CVE-2022-27776). The Authorization header went along.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI q(carmel);
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use Path::Tiny ();

my $bead = Bead::Test::bead_bin();
my $root = Path::Tiny->tempdir;
my $log = Path::Tiny->tempfile;

# a DarkPAN over http: its files by path, each request logged as "PORT PATH AUTH"
sub serve {
    my($root, $log, $redirect_to) = @_;
    my $server = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
    my $port = $server->sockport;
    my $pid = fork // die $!;
    if (!$pid) {
        while (my $c = $server->accept) {
            my $req = <$c> // next;
            my $auth = "-";
            while (my $l = <$c>) {
                last if $l =~ /^\r?\n$/;
                $auth = $1 if $l =~ /^Authorization: (.+?)\r?$/i;
            }
            my ($path) = $req =~ m{^\w+ (\S+)};
            $log->append("$port $path $auth\n");
            my $f = $root->child($path);
            if ($redirect_to && $path =~ /\.tar\.gz$/) {
                print $c "HTTP/1.0 302 Found\r\nLocation: http://127.0.0.1:$redirect_to$path\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            } elsif (-f $f) {
                my $body = $f->slurp_raw;
                print $c "HTTP/1.0 200 OK\r\nContent-Length: " . length($body) . "\r\nConnection: close\r\n\r\n$body";
            } else {
                print $c "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            }
            close $c;
        }
        exit 0;
    }
    ($port, $pid);
}

# Bead-Test-NAME-1.tar.gz on the DarkPAN, its module saying $marker; then its 02packages
my %listed;
sub release {
    my($root, $name, $marker) = @_;
    my $tar = Archive::Tar->new;
    $tar->add_data("Bead-Test-$name-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::$name", VERSION => "1");\n});
    $tar->add_data("Bead-Test-$name-1/lib/Bead/Test/$name.pm", qq{package Bead::Test::$name;\nour \$VERSION = "1";\nsub marker { "$marker" }\n1;\n});
    my $file = $root->child("authors/id/L/LO/LOCAL/Bead-Test-$name-1.tar.gz");
    $file->parent->mkpath;
    $tar->write("$file", COMPRESS_GZIP) or die $tar->error;
    $listed{$name} = 1;
    my $text = "File: 02packages.details.txt\nLine-Count: " . (keys %listed) . "\n\n" . join "", map sprintf("%-40s %s  %s\n", "Bead::Test::$_", 1, "L/LO/LOCAL/Bead-Test-$_-1.tar.gz"), sort keys %listed;
    $root->child("modules")->mkpath;
    gzip \$text => $root->child("modules/02packages.details.txt.gz")->stringify or die $GzipError;
}


release($root, 'Moved', 'moved');
my ($other, $other_pid) = serve($root, $log);
my ($port, $pid) = serve($root, $log, $other);
END { kill 'TERM', grep $_, $pid, $other_pid }

my $app = cli(clean => 1);
$app->cmd_ok($bead, 'cpanm', '-L', 'lib', '--mirror', "http://alice:s3cret\@127.0.0.1:$port", '--mirror-only', 'Bead::Test::Moved');
my @lines = $log->lines({ chomp => 1 });
ok scalar(grep m{^$port \S+\.tar\.gz Basic }, @lines), "the mirror got the login" or diag explain \@lines;
my ($redirected) = grep m{^$other \S+\.tar\.gz }, @lines;
ok $redirected, "the archive came from the other port" or diag explain \@lines;
is $redirected, "$other /authors/id/L/LO/LOCAL/Bead-Test-Moved-1.tar.gz -", "without the mirror's login";

done_testing;

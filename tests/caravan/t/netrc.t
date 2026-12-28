# caravan: a mirror's login comes from ~/.netrc (or the file $NETRC names) when its url has
# none (cpanminus #302, #258), sent as Basic auth; the password stays out of build.log, and
# a .netrc that others can read isn't used
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use MIME::Base64 ();
use Path::Tiny ();

my $caravan = Caravan::Test::caravan_bin();
my $files = Path::Tiny->tempdir;

my $tar = Archive::Tar->new;
$tar->add_data("Caravan-Test-Netrc-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Netrc", VERSION => "1");\n});
$tar->add_data("Caravan-Test-Netrc-1/lib/Caravan/Test/Netrc.pm", qq{package Caravan::Test::Netrc;\nour \$VERSION = "1";\n1;\n});
$tar->write($files->child("Caravan-Test-Netrc-1.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", 'Caravan::Test::Netrc', 1, 'L/LO/LOCAL/Caravan-Test-Netrc-1.tar.gz');
gzip \$text => $files->child('02packages.details.txt.gz')->stringify or die $GzipError;

# a DarkPAN that wants alice's password: any path is answered with the file of its last
# component's name
my $password = 'pan-s3cret';
my $want = MIME::Base64::encode_base64("alice:$password", '');
my $server = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
my $port = $server->sockport;
my $pid = fork // die $!;
if (!$pid) {
    while (my $c = $server->accept) {
        my $req = <$c> // next;
        my $auth = '';
        while (my $l = <$c>) {
            last if $l =~ /^\r?\n$/;
            $auth = $1 if $l =~ /^Authorization: Basic (\S+)/i;
        }
        my ($path) = $req =~ m{^\w+ (\S+)};
        (my $name = $path) =~ s{.*/}{};
        my $f = $files->child($name);
        if ($auth ne $want) {
            print $c "HTTP/1.0 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"pan\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        } elsif ($name ne '' && -f $f) {
            my $body = $f->slurp_raw;
            print $c "HTTP/1.0 200 OK\r\nContent-Length: " . length($body) . "\r\nConnection: close\r\n\r\n$body";
        } else {
            print $c "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        }
        close $c;
    }
    exit 0;
}
END { kill 'TERM', $pid if $pid }

my $install = sub {
    my($netrc, $mode) = @_;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror 'http://127.0.0.1:$port/';\nrequires 'Caravan::Test::Netrc';\n");
    my $file = $app->dir->child('netrc');
    $file->spew($netrc);
    chmod $mode, $file or die $!;
    $app->cmd("env", "NETRC=$file", $caravan, "install");
    $app;
};

subtest 'the login for the mirror host' => sub {
    my $app = $install->("machine example.com login bob password no\nmachine 127.0.0.1\n  login alice\n  password $password\n", 0600);
    is $app->exit_code, 0, "installed" or diag $app->stderr;
    like $app->stderr, qr{^! sending the \.netrc password for 127\.0\.0\.1 over plain http$}m, "plain http is said";
    my $log = $app->build_log;
    unlike $log . $app->stdout . $app->stderr, qr/\Q$password\E|\Q$want\E/, "the password isn't shown";
};

subtest 'no login for the host' => sub {
    my $app = $install->("machine example.com login alice password $password\ndefault login alice password $password\n", 0600);
    isnt $app->exit_code, 0, "a default entry isn't used";
    like $app->stderr, qr/401 Unauthorized/ or diag $app->stderr;
};

subtest 'a .netrc others can read' => sub {
    my $app = $install->("machine 127.0.0.1 login alice password $password\n", 0644);
    isnt $app->exit_code, 0, "isn't used";
    like $app->stderr, qr{^! \S+/netrc: others can read it \(chmod 600 it\); its login for 127\.0\.0\.1 isn't used$}m or diag $app->stderr;
};

done_testing;

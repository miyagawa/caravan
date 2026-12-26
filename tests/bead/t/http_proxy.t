# bead: fetches go through the proxy the environment names (http_proxy, HTTPS_PROXY,
# ALL_PROXY), as curl, cpanm and cpm do, except to the hosts NO_PROXY lists; a proxy that
# can't be reached fails the fetch, naming it (PER-196), in the error (PER-206)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use Path::Tiny ();

my $bead = Bead::Test::bead_bin();
my $files = Path::Tiny->tempdir;          # what the server serves, by file name
my $seen = $files->child('requests');      # the request lines it got

my $tar = Archive::Tar->new;
$tar->add_data("Bead-Test-Proxied-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Proxied", VERSION => "1");\n});
$tar->add_data("Bead-Test-Proxied-1/lib/Bead/Test/Proxied.pm", qq{package Bead::Test::Proxied;\nour \$VERSION = "1";\n1;\n});
$tar->write($files->child("Bead-Test-Proxied-1.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", 'Bead::Test::Proxied', 1, 'L/LO/LOCAL/Bead-Test-Proxied-1.tar.gz');
gzip \$text => $files->child('02packages.details.txt.gz')->stringify or die $GzipError;

# a static http server, a mirror and a proxy both: any path (or absolute url) is answered with
# the file of its last component's name; each request line is kept
my $server = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
my $port = $server->sockport;
my $pid = fork // die $!;
if (!$pid) {
    while (my $c = $server->accept) {
        my $req = <$c> // next;
        while (my $l = <$c>) { last if $l =~ /^\r?\n$/ }
        $seen->append($req);
        my ($path) = $req =~ m{^\w+ (\S+)};
        (my $name = $path) =~ s{.*/}{};
        my $f = $files->child($name);
        if ($name ne '' && -f $f) {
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
    my($mirror, @env) = @_;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Proxied';\n");
    $app->cmd("env", "-u", "no_proxy", "-u", "NO_PROXY", "-u", "http_proxy", "-u", "https_proxy", "-u", "all_proxy", "-u", "ALL_PROXY", @env, $bead, "install");
    $app;
};
my $dead = "http://127.0.0.1:1";

subtest 'a dead proxy: the fetch fails, naming it' => sub {
    my $started = time;
    my $app = $install->("http://127.0.0.1:$port/", "HTTP_PROXY=$dead", "HTTPS_PROXY=$dead");
    isnt $app->exit_code, 0, "the install fails";
    # on the terminal, not only in build.log (PER-206); a refused proxy isn't tried again
    like $app->stderr, qr{^error: Bead::Test::Proxied couldn't be looked up: no source could be reached\n(  .*\n)*  .*\(through the proxy HTTP_PROXY=\Q$dead\E\)$}m, "the error names the proxy" or diag $app->stderr;
    unlike $app->stderr, qr/isn't on/;
    cmp_ok time - $started, '<', 10, "no retries";
    my $log = $app->dir->child('.state/bead-home/build.log')->slurp;
    like $log, qr{^! http://127\.0\.0\.1:$port/modules/02packages\.details\.txt\.gz: .*\(through the proxy HTTP_PROXY=\Q$dead\E\)$}m, "the index fetch names the proxy" or diag $log;
};

subtest 'NO_PROXY: the mirror is reached directly' => sub {
    $seen->remove;
    my $app = $install->("http://127.0.0.1:$port/", "HTTP_PROXY=$dead", "HTTPS_PROXY=$dead", "NO_PROXY=example.com,127.0.0.1");
    is $app->exit_code, 0, "installed" or diag $app->stderr;
    like $seen->slurp, qr{^GET /modules/02packages\.details\.txt\.gz }m, "the server is asked for the path, as a mirror";
};

subtest 'a working proxy is asked for the whole url' => sub {
    $seen->remove;
    my $app = $install->("http://mirror.invalid/", "http_proxy=http://127.0.0.1:$port");
    is $app->exit_code, 0, "installed through it" or diag $app->stderr;
    my $reqs = $seen->slurp;
    like $reqs, qr{^GET http://mirror\.invalid/modules/02packages\.details\.txt\.gz }m, "the index";
    like $reqs, qr{^GET http://mirror\.invalid/authors/id/L/LO/LOCAL/Bead-Test-Proxied-1\.tar\.gz }m, "the archive";
};

done_testing;

# bead: a failure to fetch says why. An archive that doesn't download, or a repository that
# doesn't clone, isn't "failed to build" and isn't about the module's guessed name; a 404 isn't
# tried again; an index that can't be reached isn't "not on CPAN" (PER-164), and fails the
# lookup: no later index or CPAN answers for it (PER-239). Each error names
# the url once: an index's 401 says whose, a url target's error doesn't repeat it, and a
# missing file: archive isn't an HTTP 404 (cpanminus #337, #575). A 503 is tried again as
# many times as BEAD_RETRIES or bead.toml's install.retries say (cpanminus #380). The
# checks against a host that refuses on purpose set BEAD_RETRIES=0: retrying only waits.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use Path::Tiny ();

my $bead = Bead::Test::bead_bin();
my $files = Path::Tiny->tempdir;
my $seen = $files->child('requests');

# a mirror whose index names an archive it hasn't got; each request line is kept
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", 'Bead::Test::Gone', 1, 'L/LO/LOCAL/Bead-Test-Gone-1.tar.gz');
gzip \$text => $files->child('02packages.details.txt.gz')->stringify or die $GzipError;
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
        if ($path =~ m{^/busy/}) {
            print $c "HTTP/1.0 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        } elsif ($path =~ m{^/private/}) {
            print $c "HTTP/1.0 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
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

subtest 'a url that 404s: asked once, and the error says so' => sub {
    $seen->remove;
    my $app = cli(clean => 1);
    my $url = "http://127.0.0.1:$port/authors/id/L/LO/LOCAL/Bead-Test-Nope-1.0.tar.gz";
    $app->cmd($bead, "add", $url);
    isnt $app->exit_code, 0, "the add fails";
    like $app->stderr, qr{^error: Bead::Test::Nope \(from \Q$url\E\) couldn't be fetched: .*not found \(HTTP 404\)$}m, "the cause" or diag $app->stderr;
    unlike $app->stderr, qr/failed to build|guessed from/, "not a build failure, nor the name's";
    my @asked = grep m{Bead-Test-Nope}, $seen->lines;
    is scalar(@asked), 1, "the 404 isn't tried again" or diag @asked;
};

subtest 'an archive the mirror has lost' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Gone';\n");
    $app->cmd($bead, "install", "--default-index", "http://127.0.0.1:$port/");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: Bead::Test::Gone couldn't be fetched: http://127\.0\.0\.1:$port/authors/id/L/LO/LOCAL/Bead-Test-Gone-1\.tar\.gz: not found \(HTTP 404\)$}m or diag $app->stderr;
    unlike $app->stderr, qr/failed to build/;
};

subtest 'a repository that does not clone' => sub {
    my $app = cli(clean => 1);
    my $repo = Path::Tiny->tempdir->child('no-such-repo.git');
    $app->cmd($bead, "add", "file://$repo");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: no::such::repo \(from file://\Q$repo\E\) couldn't be fetched: cloning .* failed: fatal: .*$}m, "git's error" or diag $app->stderr;
    my @lines = grep /fatal:/, split /\n/, $app->stderr;
    is scalar(@lines), 1, "... said once" or diag $app->stderr;
    unlike $app->stderr, qr/failed to build|guessed from/;
};

subtest 'an index that is not there: not "not on CPAN"' => sub {
    local $ENV{BEAD_RETRIES} = 0;   # refused on purpose: retries only wait
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Gone';\n");
    $app->cmd($bead, "install", "--default-index", "http://127.0.0.1:1/");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: can't look Bead::Test::Gone up: the index http://127\.0\.0\.1:1 can't be read: http://127\.0\.0\.1:1/modules/02packages\.details\.txt\.gz: .*Connection}m or diag $app->stderr;
    unlike $app->stderr, qr/isn't on|mirror-only is set/;

    # cpanm's front end says it at its default level too
    $app->cmd($bead, "cpanm", "-L", "lib", "--mirror", "http://127.0.0.1:1/", "--mirror-only", "Bead::Test::Gone");
    isnt $app->exit_code, 0;
    like $app->stdout . $app->stderr, qr{^! Couldn't reach any source to look Bead::Test::Gone up:\n!   http://127\.0\.0\.1:1/modules/02packages\.details\.txt\.gz: }m or diag $app->stdout, $app->stderr;
    like $app->stdout . $app->stderr, qr{^! Couldn't find module or a distribution Bead::Test::Gone$}m;
};

subtest 'an index ahead of CPAN that is not there: the lookup fails, CPAN is not asked' => sub {
    local $ENV{BEAD_RETRIES} = 0;
    my $app = cli();
    $app->write_cpanfile("mirror 'http://127.0.0.1:1/';\nrequires 'Bead::Test::Gone';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: can't look Bead::Test::Gone up: the index http://127\.0\.0\.1:1 can't be read: }m, "names the index" or diag $app->stderr;
    unlike $app->stderr, qr/Looking modules up on CPAN|isn't on CPAN/, "no fallback to CPAN";
};

subtest 'a default index that is up: not a network error' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Elsewhere';\n");
    $app->cmd($bead, "install", "--default-index", "http://127.0.0.1:$port/");
    isnt $app->exit_code, 0;
    is $app->stderr, "error: Bead::Test::Elsewhere isn't on the index http://127.0.0.1:$port, which replaces public CPAN\n";
};

subtest 'a project install says why a fetch failed once, in the error' => sub {
    local $ENV{BEAD_RETRIES} = 0;
    my $app = cli(clean => 1);
    my $url = "http://127.0.0.1:1/Bead-Test-Nope-1.0.tar.gz";
    $app->write_cpanfile("requires 'Bead::Test::Nope', url => '$url';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: Bead::Test::Nope \(from \Q$url\E\) couldn't be fetched: }m, "the error says why" or diag $app->stderr;
    my @lines = grep /Connection|refused/i, split /\n/, $app->stderr;
    is scalar(@lines), 1, "... and nothing else says it again" or diag $app->stderr;
    unlike $app->stderr, qr/^! Failed to fetch distribution/m;

    # -v: each url's own line says why, the step's summary only that it failed
    $app->cmd($bead, "install", "-v");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^! Failed to fetch distribution \Q$url\E$}m, "-v: the summary without the reason" or diag $app->stderr;
    @lines = grep /Connection|refused/i, split /\n/, $app->stderr;
    is scalar(@lines), 2, "... said by the url's line and the error" or diag $app->stderr;
};

subtest "a dependency the engine found that didn't fetch: the error says why" => sub {
    use Bead::Test::Web;
    my $web = Bead::Test::Web->new;
    $web->release('Bead-Test-Child', '1.0');
    $web->release('Bead-Test-Parent', '1.0', requires => { 'Bead::Test::Child' => 0 });
    Path::Tiny::path($web->dir, 'cpan.metacpan.org/authors/id/B/BE/BEADTEST/Bead-Test-Child-1.0.tar.gz')->remove or die;
    local $ENV{BEAD_TEST_WEB} = $web->dir;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Bead::Test::Parent';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: Bead::Test::Child couldn't be fetched: \S+/Bead-Test-Child-1\.0\.tar\.gz: no such file$}m, "the cause" or diag $app->stderr;
    like $app->stderr, qr{^error: Bead-Test-Parent-1\.0 \(for Bead::Test::Parent\) wasn't built: what it needs failed \(Bead::Test::Child\)$}m;
    my @lines = grep /no such file/, split /\n/, $app->stderr;
    is scalar(@lines), 1, "... once" or diag $app->stderr;
};

subtest 'urls named once' => sub {
    local $ENV{BEAD_RETRIES} = 0;
    my $app = cli(clean => 1);
    $app->cmd($bead, "cpanm", "-L", "lib", "--mirror", "http://127.0.0.1:$port/private/", "--mirror-only", "Bead::Test::Gone");
    like $app->stdout . $app->stderr, qr{^!   http://127\.0\.0\.1:$port/private/modules/02packages\.details\.txt\.gz: 401 Unauthorized$}m, "an index's 401 names the url" or diag $app->stdout, $app->stderr;

    my $url = "http://127.0.0.1:$port/private/Bead-Test-Nope-1.0.tar.gz";
    $app->cmd($bead, "cpanm", "-L", "lib", $url);
    like $app->stdout . $app->stderr, qr{^! Failed to fetch distribution \Q$url\E: 401 Unauthorized$}m, "a url target's error says it once" or diag $app->stdout, $app->stderr;
    $url = "http://127.0.0.1:1/Bead-Test-Nope-1.0.tar.gz";
    $app->cmd($bead, "cpanm", "-L", "lib", $url);
    my @twice = grep { my @n = /\Q$url\E/g; @n > 1 } split /\n/, $app->stdout . $app->stderr;
    is_deeply \@twice, [], "a connection error too: no line names it twice" or diag $app->stdout, $app->stderr;

    my $missing = Path::Tiny->tempdir->child('Bead-Test-Nope-1.0.tar.gz');
    $app->cmd($bead, "cpanm", "-L", "lib", "file://$missing");
    like $app->stdout . $app->stderr, qr{^! Failed to fetch distribution file://\Q$missing\E: no such file$}m, "a missing file: archive" or diag $app->stdout, $app->stderr;
};

subtest 'a 503 is retried as BEAD_RETRIES and bead.toml say' => sub {
    my $asked = sub { scalar grep m{^GET /busy/}, $seen->lines };
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Gone';\n");
    for ([0, 1], [1, 2]) {
        my ($retries, $want) = @$_;
        $seen->remove;
        $app->cmd("env", "BEAD_DEFAULT_INDEX=http://127.0.0.1:$port/busy/", "BEAD_RETRIES=$retries", $bead, "install");
        isnt $app->exit_code, 0;
        like $app->stderr, qr{02packages\.details\.txt\.gz: 503 Service Unavailable}, "the 503 is the error" or diag $app->stderr;
        is $asked->(), $want, "BEAD_RETRIES=$retries: asked $want time(s)";
    }
    $app->dir->child('bead.toml')->spew("[install]\nretries = 0\n");
    $seen->remove;
    $app->cmd("env", "BEAD_DEFAULT_INDEX=http://127.0.0.1:$port/busy/", $bead, "install");
    is $asked->(), 1, "bead.toml's retries = 0: asked once" or diag $app->stderr;
    $app->cmd("env", "BEAD_RETRIES=nope", $bead, "install");
    is $app->exit_code, 2, "a bad BEAD_RETRIES fails at startup";
    like $app->stderr, qr/BEAD_RETRIES must be a number of retries/;
};

done_testing;

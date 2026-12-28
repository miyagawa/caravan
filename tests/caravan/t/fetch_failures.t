# caravan: a failure to fetch says why. An archive that doesn't download, or a repository that
# doesn't clone, isn't "failed to build" and isn't about the module's guessed name; a 404 isn't
# tried again; an index that can't be reached isn't "not on CPAN" (PER-164), and fails the
# lookup: no later index or CPAN answers for it (PER-239). Each error names
# the url once: an index's 401 says whose, a url target's error doesn't repeat it, and a
# missing file: archive isn't an HTTP 404 (cpanminus #337, #575). A 503 is tried again as
# many times as CARAVAN_RETRIES or caravan.toml's install.retries say (cpanminus #380). The
# checks against a host that refuses on purpose set CARAVAN_RETRIES=0: retrying only waits.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use Path::Tiny ();

my $caravan = Caravan::Test::caravan_bin();
my $files = Path::Tiny->tempdir;
my $seen = $files->child('requests');

# a mirror whose index names an archive it hasn't got; each request line is kept
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", 'Caravan::Test::Gone', 1, 'L/LO/LOCAL/Caravan-Test-Gone-1.tar.gz');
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
    my $url = "http://127.0.0.1:$port/authors/id/L/LO/LOCAL/Caravan-Test-Nope-1.0.tar.gz";
    $app->run("add", "Caravan::Test::Nope\@$url");
    isnt $app->exit_code, 0, "the add fails";
    like $app->stderr, qr{^error: Caravan::Test::Nope \(from \Q$url\E\) couldn't be fetched: .*not found \(HTTP 404\)$}m, "the cause" or diag $app->stderr;
    unlike $app->stderr, qr/failed to build|guessed from/, "not a build failure, nor the name's";
    my @asked = grep m{Caravan-Test-Nope}, $seen->lines;
    is scalar(@asked), 1, "the 404 isn't tried again" or diag @asked;
};

subtest 'an archive the mirror has lost' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Gone';\n");
    $app->run("install", "--default-index", "http://127.0.0.1:$port/");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: Caravan::Test::Gone couldn't be fetched: http://127\.0\.0\.1:$port/authors/id/L/LO/LOCAL/Caravan-Test-Gone-1\.tar\.gz: not found \(HTTP 404\)$}m or diag $app->stderr;
    unlike $app->stderr, qr/failed to build/;
};

subtest 'a repository that does not clone' => sub {
    my $app = cli(clean => 1);
    my $repo = Path::Tiny->tempdir->child('no-such-repo.git');
    $app->run("add", "Caravan::Test::NoRepo\@git+file://$repo");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: Caravan::Test::NoRepo \(from file://\Q$repo\E\) couldn't be fetched: cloning .* failed: fatal: .*$}m, "git's error" or diag $app->stderr;
    my @lines = grep /fatal:/, split /\n/, $app->stderr;
    is scalar(@lines), 1, "... said once" or diag $app->stderr;
    unlike $app->stderr, qr/failed to build|guessed from/;
};

subtest 'an index that is not there: not "not on CPAN"' => sub {
    local $ENV{CARAVAN_RETRIES} = 0;   # refused on purpose: retries only wait
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Gone';\n");
    $app->run("install", "--default-index", "http://127.0.0.1:1/");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: can't look Caravan::Test::Gone up: the index http://127\.0\.0\.1:1 can't be read: http://127\.0\.0\.1:1/modules/02packages\.details\.txt\.gz: .*Connection}m or diag $app->stderr;
    unlike $app->stderr, qr/isn't on|mirror-only is set/;
};

subtest 'an index ahead of CPAN that is not there: the lookup fails, CPAN is not asked' => sub {
    local $ENV{CARAVAN_RETRIES} = 0;
    my $app = cli();
    $app->write_cpanfile("mirror 'http://127.0.0.1:1/';\nrequires 'Caravan::Test::Gone';\n");
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: can't look Caravan::Test::Gone up: the index http://127\.0\.0\.1:1 can't be read: }m, "names the index" or diag $app->stderr;
    unlike $app->stderr, qr/Looking modules up on CPAN|isn't on CPAN/, "no fallback to CPAN";
};

subtest 'a default index that is up: not a network error' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Elsewhere';\n");
    $app->run("install", "--default-index", "http://127.0.0.1:$port/");
    isnt $app->exit_code, 0;
    is $app->stderr, "error: Caravan::Test::Elsewhere isn't on the index http://127.0.0.1:$port, which replaces public CPAN\n";
};

subtest 'a project install says why a fetch failed once, in the error' => sub {
    local $ENV{CARAVAN_RETRIES} = 0;
    my $app = cli(clean => 1);
    my $url = "http://127.0.0.1:1/Caravan-Test-Nope-1.0.tar.gz";
    $app->write_cpanfile("requires 'Caravan::Test::Nope', url => '$url';\n");
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: Caravan::Test::Nope \(from \Q$url\E\) couldn't be fetched: }m, "the error says why" or diag $app->stderr;
    my @lines = grep /Connection|refused/i, split /\n/, $app->stderr;
    is scalar(@lines), 1, "... and nothing else says it again" or diag $app->stderr;
    unlike $app->stderr, qr/^! Failed to fetch distribution/m;

    # -v: each url's own line says why, the step's summary only that it failed
    $app->run("install", "-v");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^! Failed to fetch distribution \Q$url\E$}m, "-v: the summary without the reason" or diag $app->stderr;
    @lines = grep /Connection|refused/i, split /\n/, $app->stderr;
    is scalar(@lines), 2, "... said by the url's line and the error" or diag $app->stderr;
};

subtest "a dependency the engine found that didn't fetch: the error says why" => sub {
    use Caravan::Test::Web;
    my $web = Caravan::Test::Web->new;
    $web->release('Caravan-Test-Child', '1.0');
    $web->release('Caravan-Test-Parent', '1.0', requires => { 'Caravan::Test::Child' => 0 });
    Path::Tiny::path($web->dir, 'cpan.metacpan.org/authors/id/C/CA/CARAVANTEST/Caravan-Test-Child-1.0.tar.gz')->remove or die;
    local $ENV{CARAVAN_TEST_WEB} = $web->dir;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Caravan::Test::Parent';\n");
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: Caravan::Test::Child couldn't be fetched: \S+/Caravan-Test-Child-1\.0\.tar\.gz: no such file$}m, "the cause" or diag $app->stderr;
    like $app->stderr, qr{^error: Caravan-Test-Parent-1\.0 \(for Caravan::Test::Parent\) wasn't built: what it needs failed \(Caravan::Test::Child\)$}m;
    my @lines = grep /no such file/, split /\n/, $app->stderr;
    is scalar(@lines), 1, "... once" or diag $app->stderr;
};

subtest 'urls named once' => sub {
    local $ENV{CARAVAN_RETRIES} = 0;
    my $app = cli(clean => 1);
    $app->run("lib", "install", "-L", "lib", "--default-index", "http://127.0.0.1:$port/private/", "Caravan::Test::Gone");
    like $app->stdout . $app->stderr, qr{^!   the index http://127\.0\.0\.1:$port/private can't be read: http://127\.0\.0\.1:$port/private/modules/02packages\.details\.txt\.gz: 401 Unauthorized$}m, "an index's 401 names the url" or diag $app->stdout, $app->stderr;

    my $url = "http://127.0.0.1:$port/private/Caravan-Test-Nope-1.0.tar.gz";
    $app->run("lib", "install", "-L", "lib", $url);
    like $app->stdout . $app->stderr, qr{^! Failed to fetch distribution \Q$url\E: 401 Unauthorized$}m, "a url target's error says it once" or diag $app->stdout, $app->stderr;
    $url = "http://127.0.0.1:1/Caravan-Test-Nope-1.0.tar.gz";
    $app->run("lib", "install", "-L", "lib", $url);
    my @twice = grep { my @n = /\Q$url\E/g; @n > 1 } split /\n/, $app->stdout . $app->stderr;
    is_deeply \@twice, [], "a connection error too: no line names it twice" or diag $app->stdout, $app->stderr;

    my $missing = Path::Tiny->tempdir->child('Caravan-Test-Nope-1.0.tar.gz');
    $app->run("lib", "install", "-L", "lib", "$missing");
    like $app->stderr, qr{^error: \Q$missing\E: no such file or directory$}m, "a missing archive file, named once" or diag $app->stdout, $app->stderr;
    is $app->exit_code, 2, "a usage error: nothing is fetched";
};

subtest 'a 503 is retried as CARAVAN_RETRIES and caravan.toml say' => sub {
    my $asked = sub { scalar grep m{^GET /busy/}, $seen->lines };
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Gone';\n");
    for ([0, 1], [1, 2]) {
        my ($retries, $want) = @$_;
        $seen->remove;
        $app->cmd("env", "CARAVAN_DEFAULT_INDEX=http://127.0.0.1:$port/busy/", "CARAVAN_RETRIES=$retries", $caravan, "install");
        isnt $app->exit_code, 0;
        like $app->stderr, qr{02packages\.details\.txt\.gz: 503 Service Unavailable}, "the 503 is the error" or diag $app->stderr;
        is $asked->(), $want, "CARAVAN_RETRIES=$retries: asked $want time(s)";
    }
    $app->dir->child('caravan.toml')->spew("[install]\nretries = 0\n");
    $seen->remove;
    $app->cmd("env", "CARAVAN_DEFAULT_INDEX=http://127.0.0.1:$port/busy/", $caravan, "install");
    is $asked->(), 1, "caravan.toml's retries = 0: asked once" or diag $app->stderr;
    $app->cmd("env", "CARAVAN_RETRIES=nope", $caravan, "install");
    is $app->exit_code, 2, "a bad CARAVAN_RETRIES fails at startup";
    like $app->stderr, qr/CARAVAN_RETRIES must be a number of retries/;
};

done_testing;

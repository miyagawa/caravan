# bead: a failure to fetch says why. An archive that doesn't download, or a repository that
# doesn't clone, isn't "failed to build" and isn't about the module's guessed name; a 404 isn't
# tried again; a mirror that can't be reached isn't "not on CPAN" (PER-164). Each error names
# the url once: an index's 401 says whose, a url target's error doesn't repeat it, and a
# missing file: archive isn't an HTTP 404 (cpanminus #337, #575). A 503 is tried again as
# many times as BEAD_RETRIES or bead.toml's install.retries say (cpanminus #380)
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
    $app->write_cpanfile("mirror 'http://127.0.0.1:$port/';\nrequires 'Bead::Test::Gone';\n");
    $app->cmd("env", "BEAD_MIRROR_ONLY=1", $bead, "install");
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
    unlike $app->stderr, qr/failed to build|guessed from/;
};

subtest 'a mirror that is not there: not "not on CPAN"' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror 'http://127.0.0.1:1/';\nrequires 'Bead::Test::Gone';\n");
    $app->cmd("env", "BEAD_MIRROR_ONLY=1", $bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: Bead::Test::Gone couldn't be looked up: no source could be reached\n  http://127\.0\.0\.1:1/modules/02packages\.details\.txt\.gz: .*Connection}m or diag $app->stderr;
    unlike $app->stderr, qr/isn't on|mirror-only is set/;

    # cpanm's front end says it at its default level too
    $app->cmd($bead, "cpanm", "-L", "lib", "--mirror", "http://127.0.0.1:1/", "--mirror-only", "Bead::Test::Gone");
    isnt $app->exit_code, 0;
    like $app->stdout . $app->stderr, qr{^! Couldn't reach any source to look Bead::Test::Gone up:\n!   http://127\.0\.0\.1:1/modules/02packages\.details\.txt\.gz: }m or diag $app->stdout, $app->stderr;
    like $app->stdout . $app->stderr, qr{^! Couldn't find module or a distribution Bead::Test::Gone$}m;
};

subtest 'a mirror that is not there, without mirror-only: said once, then CPAN' => sub {
    my $app = cli();
    $app->write_cpanfile("mirror 'http://127.0.0.1:1/';\nrequires 'Bead::Test::Gone';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "not on CPAN either";
    my @warned = $app->stderr =~ m{^! Can't fetch the mirror's index: http://127\.0\.0\.1:1/modules/02packages\.details\.txt\.gz: .*Connection.*\n! Looking modules up on CPAN instead}mg;
    is scalar(@warned), 1, "the mirror is named once" or diag $app->stderr;
    $app->cmd($bead, "install", "-q");
    unlike $app->stderr, qr/Can't fetch the mirror's index/, "-q: errors only";
};

subtest 'mirror-only with the mirror up: not a network error' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror 'http://127.0.0.1:$port/';\nrequires 'Bead::Test::Elsewhere';\n");
    $app->cmd("env", "BEAD_MIRROR_ONLY=1", $bead, "install");
    isnt $app->exit_code, 0;
    is $app->stderr, "error: Bead::Test::Elsewhere isn't on the project's mirror, and mirror-only is set: CPAN wasn't asked\n";
};

subtest 'urls named once' => sub {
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
    $app->write_cpanfile("mirror 'http://127.0.0.1:$port/busy/';\nrequires 'Bead::Test::Gone';\n");
    for ([0, 1], [1, 2]) {
        my ($retries, $want) = @$_;
        $seen->remove;
        $app->cmd("env", "BEAD_MIRROR_ONLY=1", "BEAD_RETRIES=$retries", $bead, "install");
        isnt $app->exit_code, 0;
        like $app->stderr, qr{02packages\.details\.txt\.gz: 503 Service Unavailable}, "the 503 is the error" or diag $app->stderr;
        is $asked->(), $want, "BEAD_RETRIES=$retries: asked $want time(s)";
    }
    $app->dir->child('bead.toml')->spew("[install]\nretries = 0\n");
    $seen->remove;
    $app->cmd("env", "BEAD_MIRROR_ONLY=1", $bead, "install");
    is $asked->(), 1, "bead.toml's retries = 0: asked once" or diag $app->stderr;
    $app->cmd("env", "BEAD_RETRIES=nope", $bead, "install");
    is $app->exit_code, 2, "a bad BEAD_RETRIES fails at startup";
    like $app->stderr, qr/BEAD_RETRIES must be a number of retries/;
};

done_testing;

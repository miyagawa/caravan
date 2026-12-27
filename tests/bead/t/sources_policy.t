# bead: what a run may contact (PER-155). A default index that replaces public CPAN
# (BEAD_DEFAULT_INDEX, PER-239) is the only package service: a DarkPAN's package and
# release names never reach cpanmetadb, MetaCPAN or CPAN's index, for install, update, add
# or list --outdated, under a cooldown and a requires 'perl' alike. The advisory feeds, which send no names, are still fetched.
# `bead install --cached` contacts nothing. Each run goes through a recording proxy that
# refuses everything: what it saw is what would have left the machine. `bead package
# --cached` contacts nothing either.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Bead::Test::Web;
use IO::Socket::INET;
use Path::Tiny ();

my $bead = Bead::Test::bead_bin();

# the DarkPAN: Bead::Test::Web's releases, without BEAD_TEST_WEB (which makes it a stand-in
# for public CPAN)
my $web = Bead::Test::Web->new;
$web->release('Bead-Test-Private', '1.0');
# served over http (reached directly: NO_PROXY), as `bead package` copies from the
# download cache, which a file: mirror's archives skip
my $mirror = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
my $darkpan = "http://127.0.0.1:" . $mirror->sockport . "/";
my $mpid = fork // die $!;
if (!$mpid) {
    while (my $c = $mirror->accept) {
        my $req = <$c> // next;
        while (my $l = <$c>) { last if $l =~ /^\r?\n$/ }
        my ($path) = $req =~ m{^\w+ /(\S*)};
        my $f = Path::Tiny::path("$web->{dir}/cpan.metacpan.org/$path");
        if ($path !~ /\.\./ && -f $f) {
            my $body = $f->slurp_raw;
            print $c "HTTP/1.0 200 OK\r\nContent-Length: " . length($body) . "\r\nConnection: close\r\n\r\n$body";
        } else {
            print $c "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        }
        close $c;
    }
    exit 0;
}
END { kill 'TERM', $mpid if $mpid }

# a proxy that refuses every request, keeping each request line (CONNECT host:443 for https)
my $seen = Path::Tiny->tempfile;
my $server = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
my $proxy = "http://127.0.0.1:" . $server->sockport;
my $pid = fork // die $!;
if (!$pid) {
    while (my $c = $server->accept) {
        my $req = <$c> // next;
        while (my $l = <$c>) { last if $l =~ /^\r?\n$/ }
        $seen->append($req);
        print $c "HTTP/1.0 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        close $c;
    }
    exit 0;
}
END { kill 'TERM', $pid if $pid }

my @proxied = ("env", map(("-u", $_), qw(no_proxy http_proxy https_proxy all_proxy BEAD_TEST_WEB)),
    "HTTP_PROXY=$proxy", "HTTPS_PROXY=$proxy", "ALL_PROXY=$proxy", "NO_PROXY=127.0.0.1",
    # the feeds over plain http, so the proxy sees their urls
    "BEAD_AUDIT_RELEASE_URL=http://audit.invalid/release.json", "BEAD_AUDIT_FEED_URL=http://audit.invalid/feed.json");
my $run = sub {
    my($app, @args) = @_;
    $seen->spew("");
    $app->cmd(@proxied, @args);
    [ grep !m{^GET http://audit\.invalid/}, $seen->lines ];
};

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'Bead::Test::Private';\n");
my @mo = ("BEAD_DEFAULT_INDEX=$darkpan", "BEAD_COOLDOWN=1d", $bead);
(my $shown = $darkpan) =~ s{/$}{};

subtest 'the default index' => sub {
    my $public = $run->($app, @mo, "install");
    is $app->exit_code, 0, "install" or diag $app->stderr;
    is_deeply $public, [], "install: nothing public" or diag @$public;

    # a newer release on the DarkPAN (its index read afresh)
    $web->release('Bead-Test-Private', '2.0');
    $app->dir->child('.state/cache/sources')->remove_tree({ safe => 0 });

    $public = $run->($app, @mo, "list", "--outdated");
    like $app->stdout, qr/^Bead-Test-Private 1\.0 -> 2\.0 /m, "list --outdated: from the index" or diag $app->stdout, $app->stderr;
    is_deeply $public, [], "list --outdated: nothing public" or diag @$public;

    # the index's latest doesn't fit: not asked of cpanmetadb or MetaCPAN, and it says so
    $public = $run->($app, @mo, "update", 'Bead::Test::Private@3.0');
    isnt $app->exit_code, 0, "update to a version the index lacks";
    like $app->stderr, qr/^error: can't find Bead::Test::Private \(== 3\.0\) on the index \Q$shown\E, which replaces public CPAN$/m, "says why" or diag $app->stderr;
    is_deeply $public, [], "update: nothing public" or diag @$public;

    $public = $run->($app, @mo, "update");
    is $app->exit_code, 0, "update" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Private-2\.0$/m, "to the index's latest (not dated: a DarkPAN's)";
    is_deeply $public, [], "update: nothing public" or diag @$public;

    $public = $run->($app, @mo, "add", "Bead::Test::Missing");
    isnt $app->exit_code, 0, "add a module the index lacks";
    like $app->stderr, qr/Bead::Test::Missing isn't on the index \Q$shown\E, which replaces public CPAN/, "says why" or diag $app->stderr;
    is_deeply $public, [], "add: nothing public" or diag @$public;
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'Bead::Test::Private';\n");

    # the feeds name no packages: fetched (refused here), and nothing else
    $seen->spew("");
    $app->cmd(@proxied, @mo, "audit");
    like $seen->slurp, qr{^GET http://audit\.invalid/}m, "audit fetches the feeds";
    unlike $seen->slurp, qr{^(?!GET http://audit\.invalid/)}m, "and nothing else" or diag $seen->slurp;
};

subtest '--cached' => sub {
    $app->cmd_ok("env", "BEAD_DEFAULT_INDEX=$darkpan", $bead, "package");
    ok -e $app->dir->child('vendor/cache/modules/02packages.details.txt.gz'), "vendor/cache";
    my $public = $run->($app, "BEAD_DEFAULT_INDEX=$darkpan", $bead, "package", "--cached");
    is $app->exit_code, 0, "package --cached" or diag $app->stderr;
    is_deeply $public, [], "package --cached: nothing public" or diag @$public;
    # a fresh machine, no snapshot: the release is looked up and dated (the cooldown) afresh
    $app->dir->child($_)->remove_tree({ safe => 0 }) for '.state', '.bead', 'local';
    $app->dir->child('cpanfile.snapshot')->remove;
    $public = $run->($app, "BEAD_COOLDOWN=1d", $bead, "install", "--cached");
    is $app->exit_code, 0, "install --cached" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Private-2\.0$/m, "from vendor/cache";
    is_deeply $public, [], "nothing public" or diag @$public;
    unlike $seen->slurp, qr/audit\.invalid/, "not the advisory feeds either";
};

done_testing;

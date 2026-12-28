# caravan: package indexes (PER-239). A project's cpanfile `mirror` lines and caravan.toml's
# [[index]] entries are asked in order before the default, public CPAN; the first that
# lists a module owns it at every version, and a version it can't satisfy fails naming it
# (cpanminus #703). A default index replaces public CPAN and all of its services. A module
# pinned to an index (`mirror =>`, [sources], an explicit index) comes from it alone.
# Downloads follow the index a release was found on. Each private index here is a
# recording HTTP server; with public CPAN replaced, a recording proxy that refuses
# everything stands in for the internet, so what it saw is what would have left the
# machine.
use strict;
# Checks against hosts that refuse or fail on purpose need no retries; fetch_failures.t
# tests those.
$ENV{CARAVAN_RETRIES} = 0;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir ();
use Caravan::Test::Web;
use IO::Socket::INET;
use Path::Tiny ();
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);

# The checks run in parts of 9 subtests, so prove -j runs them side by side: this file runs
# the first part, t/indexes_2.t to t/indexes_5.t (which run this file) the next ones, the
# last of them every subtest past the fourth part. Each part sets up the servers and
# fixtures below for itself.
our $INDEXES_PART;
{
    my $n = 0;
    no warnings 'redefine';
    *subtest = sub {
        my $part = 1 + int($n++ / 9);
        $part = 5 if $part > 5;   # the last part takes the rest
        return if $part != ($INDEXES_PART // 1);
        goto &Test::More::subtest;
    };
}

my $caravan = Caravan::Test::caravan_bin();
my @kids;
END { kill 'TERM', @kids if @kids }

# an HTTP server for $root, keeping each request's path in the file it returns; `only`
# serves just what matches (a proxy of authors/id alone)
sub serve {
    my($root, %opt) = @_;
    my $seen = Path::Tiny->tempfile;
    my $s = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 50, ReuseAddr => 1) or die $!;
    my $pid = fork // die $!;
    if (!$pid) {
        while (my $c = $s->accept) {
            my $req = <$c> // next;
            while (my $l = <$c>) { last if $l =~ /^\r?\n$/ }
            my($path) = $req =~ m{^\w+ /(\S*)};
            $seen->append("/$path\n");
            $path =~ s/[?#].*//s;
            my $f = Path::Tiny::path("$root/$path");
            if ($path !~ /\.\./ && (!$opt{only} || $path =~ $opt{only}) && -f $f) {
                my $body = $f->slurp_raw;
                print $c "HTTP/1.0 200 OK\r\nContent-Length: " . length($body) . "\r\nConnection: close\r\n\r\n$body";
            } else {
                print $c "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            }
            close $c;
        }
        exit 0;
    }
    push @kids, $pid;
    return ("http://127.0.0.1:" . $s->sockport, $seen);
}
my $asked = sub { my $seen = shift; $seen->spew("") if @_; [ $seen->lines({ chomp => 1 }) ] };
my $tarballs = sub { [ map m{/([^/]+\.tar\.gz)$}, @{$_[0]} ] };

# public CPAN: Caravan::Test::Web, read with CARAVAN_TEST_WEB
my $web = Caravan::Test::Web->new;
$web->release('Caravan-Test-Public', '1.0');
$web->release('Caravan-Test-Shared', '1.4');
$web->release('Caravan-Test-Pinned', '1.0');
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $cpan = $web->mirror;

# pan.corp: the company's modules, a patched copy of Shared, and a Public newer than CPAN's
my $corp_web = Caravan::Test::Web->new;
$corp_web->release('Caravan-Test-Corp', '1.0');
$corp_web->release('Caravan-Test-Shared', '1.2');
$corp_web->release('Caravan-Test-Public', '9.0');
my($corp, $corp_seen) = serve("$corp_web->{dir}/cpan.metacpan.org");

# cpan.corp: a full copy of CPAN (Public, Shared and Pinned), and an authors/id-only proxy of it
my($proxy, $proxy_seen) = serve("$web->{dir}/cpan.metacpan.org");
my($archives, $archives_seen) = serve("$web->{dir}/cpan.metacpan.org", only => qr{^authors/id/});

# the internet, refusing everything and recording each request
my $net_seen = Path::Tiny->tempfile;
my $net = do {
    my $s = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 50, ReuseAddr => 1) or die $!;
    my $pid = fork // die $!;
    if (!$pid) {
        while (my $c = $s->accept) {
            my $req = <$c> // next;
            while (my $l = <$c>) { last if $l =~ /^\r?\n$/ }
            $net_seen->append($req);
            print $c "HTTP/1.0 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            close $c;
        }
        exit 0;
    }
    push @kids, $pid;
    "http://127.0.0.1:" . $s->sockport;
};
# no CARAVAN_TEST_WEB: https://www.cpan.org and the rest are the proxy's to refuse; the feeds
# over http, so the proxy sees their urls (and they're left out of what's counted)
my @offline = ("env", map(("-u", $_), qw(no_proxy http_proxy https_proxy all_proxy CARAVAN_TEST_WEB)),
    "HTTP_PROXY=$net", "HTTPS_PROXY=$net", "ALL_PROXY=$net", "NO_PROXY=127.0.0.1",
    "CARAVAN_AUDIT_RELEASE_URL=http://audit.invalid/release.json", "CARAVAN_AUDIT_FEED_URL=http://audit.invalid/feed.json");
my $public = sub { [ grep !m{^GET http://audit\.invalid/}, $net_seen->lines ] };

my $version = sub {
    my($app, $module) = @_;
    $app->run("exec", "perl", "-M$module", "-e", "print $module->VERSION");
    $app->stdout;
};
my $pinned = sub { [ $_[0]->dir->child('cpanfile.snapshot')->slurp =~ /^  (\S+)$/mg ] };

subtest 'a private index, then CPAN' => sub {
    for my $how ('cpanfile', 'caravan.toml') {
        my $app = cli(clean => 1);
        if ($how eq 'cpanfile') {
            $app->write_cpanfile("mirror '$corp/';\nmirror '$cpan';\nrequires 'Caravan::Test::Corp';\nrequires 'Caravan::Test::Pinned';\n");
        } else {
            $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Corp';\nrequires 'Caravan::Test::Pinned';\n");
            $app->write_file('caravan.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\n});
        }
        $asked->($corp_seen, 1);
        $app->run_ok("install");
        is_deeply $pinned->($app), ['Caravan-Test-Corp-1.0', 'Caravan-Test-Pinned-1.0'], "$how: each from where it's listed";
        is_deeply $tarballs->($asked->($corp_seen)), ['Caravan-Test-Corp-1.0.tar.gz'], "$how: the corp index serves its own archive, no other";
    }
};

subtest 'the first index that lists a module owns it' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nmirror '$cpan';\nrequires 'Caravan::Test::Shared';\n");
    $app->run_ok("install");
    is $version->($app, 'Caravan::Test::Shared'), "1.2", "the patched copy, not CPAN's newer 1.4";

    $app->write_cpanfile("mirror '$corp/';\nmirror '$cpan';\nrequires 'Caravan::Test::Shared', '1.3';\n");
    $app->run("install");
    isnt $app->exit_code, 0, "a version it hasn't got fails";
    like $app->stderr, qr/Caravan::Test::Shared .*on the index \Q$corp\E .*: that index lists Caravan::Test::Shared, so no later index or CPAN is asked for it/, "naming the index" or diag $app->stderr;
    is $version->($app, 'Caravan::Test::Shared'), "1.2", "CPAN's 1.4 isn't taken";
};

# a Git root with caravan.toml and no cpanfile: `caravan add` looks the name up in the project's
# indexes before it starts the project, not on public CPAN
subtest 'caravan add starting a project looks names up in its caravan.toml indexes' => sub {
    my $app = cli(clean => 1);
    $app->dir->child('cpanfile')->remove;
    $app->cmd_ok("git", "init", "-q", ".");
    $app->write_file('caravan.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\ndefault = true\n});
    $net_seen->spew("");
    $app->cmd(@offline, $caravan, "add", "Caravan::Test::Corp");
    is $app->exit_code, 0, "the default index has it" or diag $app->stderr;
    like $app->dir->child('cpanfile')->slurp, qr/^requires 'Caravan::Test::Corp';$/m;
    is_deeply $public->(), [], "nothing public asked" or diag @{$public->()};
};

subtest 'a default index replaces public CPAN' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Public';\nrequires 'perl', '5.008001';\n");
    $app->write_file('caravan.toml', qq{[[index]]\nname = "cpan-proxy"\nurl = "$proxy/"\ndefault = true\n});
    $net_seen->spew("");
    $app->cmd_ok(@offline, "CARAVAN_COOLDOWN=1d", $caravan, "install");
    is_deeply $public->(), [], "nothing public: no cpanmetadb, MetaCPAN or www.cpan.org" or diag @{$public->()};
    is $version->($app, 'Caravan::Test::Public'), "1.0";

    $net_seen->spew("");
    $app->cmd(@offline, $caravan, "update", 'Caravan::Test::Public@0.5');
    isnt $app->exit_code, 0, "no history under it: an older release fails";
    like $app->stderr, qr/Caravan::Test::Public .*on the index cpan-proxy \(\Q$proxy\E\/?\), which replaces public CPAN/, "naming the index" or diag $app->stderr;
    is_deeply $public->(), [], "update: nothing public" or diag @{$public->()};
};

subtest 'CI swaps public CPAN for a copy of it: --frozen' => sub {
    # resolved against CPAN and the team's index, with the hashes
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Caravan::Test::Corp';\nrequires 'Caravan::Test::Pinned';\n");
    # (public CPAN here is CARAVAN_TEST_WEB's, named as the default)
    $app->run_ok("install", "--default-index", $cpan);
    ok -e $app->dir->child('cpanfile.snapshot.sha256'), "the hashes";
    $app->dir->child($_)->remove_tree({ safe => 0 }) for 'local', '.state';

    # CI: the copy serves authors/id alone; the team's index its own archives
    $asked->($corp_seen, 1);
    $asked->($archives_seen, 1);
    $net_seen->spew("");
    $app->cmd_ok(@offline, $caravan, "install", "--frozen", "--default-index", "$archives/");
    is_deeply $pinned->($app), ['Caravan-Test-Corp-1.0', 'Caravan-Test-Pinned-1.0'];
    is $version->($app, 'Caravan::Test::Pinned'), "1.0";
    is_deeply $public->(), [], "nothing public" or diag @{$public->()};
    my @archives = @{$asked->($archives_seen)};
    is_deeply [grep !m{^/authors/id/}, @archives], [], "the copy: no 02packages, archives only" or diag @archives;
    ok +(grep /Caravan-Test-Pinned-1\.0\.tar\.gz$/, @archives), "CPAN's dist from the copy" or diag "copy: @archives\ncorp: @{$asked->($corp_seen)}\n", $app->stderr;
    ok +(grep /Caravan-Test-Corp-1\.0\.tar\.gz$/, @{$asked->($corp_seen)}), "the team's from the team's index";

    # the hashes are what says which index's archive it is
    $app->dir->child($_)->remove_tree({ safe => 0 }) for 'local', '.state';
    my $lock = $app->dir->child('cpanfile.snapshot.sha256');
    my $hashes = $lock->slurp;
    $lock->spew(join "", grep !/Caravan-Test-Corp/, split /^/, $hashes);
    $app->cmd(@offline, $caravan, "install", "--frozen", "--default-index", "$archives/");
    isnt $app->exit_code, 0, "an archive without its hash fails";
    like $app->stderr, qr/Caravan-Test-Corp-1\.0\.tar\.gz has no hash in cpanfile\.snapshot\.sha256/ or diag $app->stderr;
    $lock->remove;
    $app->cmd(@offline, $caravan, "install", "--frozen", "--default-index", "$archives/");
    isnt $app->exit_code, 0, "so does a missing cpanfile.snapshot.sha256";
    like $app->stderr, qr/there's no \S+cpanfile\.snapshot\.sha256, and with --frozen an install from more than one package index needs it/ or diag $app->stderr;
};

subtest 'the command line' => sub {
    my $lib = Path::Tiny->tempdir;
    my $app = cli(clean => 1);
    $app->run_ok("lib", "install", "-L", "$lib", "-i", "$corp/", "--default-index", $cpan, "Caravan::Test::Corp", "Caravan::Test::Pinned");
    ok -f "$lib/lib/perl5/Caravan/Test/Corp.pm", "-i: the corp index's";
    ok -f "$lib/lib/perl5/Caravan/Test/Pinned.pm", "then CPAN's";

    $lib = Path::Tiny->tempdir;
    $net_seen->spew("");
    $app->cmd_ok(@offline, $caravan, "lib", "install", "-L", "$lib", "--default-index", "$proxy/", "Caravan::Test::Pinned");
    ok -f "$lib/lib/perl5/Caravan/Test/Pinned.pm", "--default-index: from it";
    is_deeply $public->(), [], "nothing public" or diag @{$public->()};

    $app->run("lib", "install", "-L", "$lib", "-i", "", "Caravan::Test::Pinned");
    is $app->exit_code, 2, "an empty -i is an error";
    $app->run("lib", "install", "-L", "$lib", "--default-index", "$proxy/", "--default-index", "$corp/", "Caravan::Test::Pinned");
    is $app->exit_code, 2, "so is a second --default-index";
};

subtest 'caravan add -i saves the index' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Pinned';\n");
    $app->write_file('caravan.toml', "[install]\nshow-logs = false\n");
    $app->run_ok("add", "-i", "$corp/", "Caravan::Test::Corp");
    like $app->dir->child('caravan.toml')->slurp, qr{\A\[install\]\nshow-logs = false\n\n\[\[index\]\]\nname = "127\.0\.0\.1-\d+"\nurl = "\Q$corp\E/"\n\z}, "an [[index]] named by its host" or diag $app->dir->child('caravan.toml')->slurp;
    like $app->dir->child('cpanfile')->slurp, qr/^requires 'Caravan::Test::Corp';$/m;
    $app->run_ok("install");
    is_deeply $pinned->($app), ['Caravan-Test-Corp-1.0', 'Caravan-Test-Pinned-1.0'], "caravan install then finds it there";

    # a failed add takes back both files
    my %before = map { $_ => $app->dir->child($_)->slurp } 'cpanfile';
    $app->dir->child('caravan.toml')->remove;
    $app->run("add", "-i", "$corp/", "Caravan::Test::Missing");
    isnt $app->exit_code, 0;
    is $app->dir->child('cpanfile')->slurp, $before{cpanfile}, "the cpanfile is restored";
    ok !-e $app->dir->child('caravan.toml'), "and the caravan.toml it wrote removed" or diag $app->stderr;

    (my $login = "$corp/") =~ s{http://}{http://alice:s3cret\@};
    $app->run("add", "-i", $login, "Caravan::Test::Corp");
    isnt $app->exit_code, 0, "a login isn't saved";
    like $app->stderr, qr/\.netrc/ or diag $app->stderr;
    unlike $app->stderr, qr/s3cret/;
};

subtest 'a module pinned to an index comes from it alone' => sub {
    for my $how ('mirror =>', '[sources]') {
        my $app = cli(clean => 1);
        if ($how eq 'mirror =>') {
            $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Corp', mirror => '$corp/';\nrequires 'Caravan::Test::Public';\n");
        } else {
            $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Corp';\nrequires 'Caravan::Test::Public';\n");
            $app->write_file('caravan.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\nexplicit = true\n\n[sources]\n"Caravan::Test::Corp" = { index = "corp" }\n});
        }
        $app->run_ok("install");
        is $version->($app, 'Caravan::Test::Corp'), "1.0", "$how: the pinned module";
        is $version->($app, 'Caravan::Test::Public'), "1.0", "$how: the rest from CPAN, not the corp index's 9.0";

        # pinned to an index without it: CPAN has it, and isn't asked
        $app->write_cpanfile($how eq 'mirror =>'
            ? "mirror '$cpan';\nrequires 'Caravan::Test::Pinned', mirror => '$corp/';\n"
            : "mirror '$cpan';\nrequires 'Caravan::Test::Pinned';\n");
        $app->write_file('caravan.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\nexplicit = true\n\n[sources]\n"Caravan::Test::Pinned" = { index = "corp" }\n}) if $how eq '[sources]';
        $app->run("install");
        isnt $app->exit_code, 0, "$how: not on its index";
        like $app->stderr, qr/Caravan::Test::Pinned isn't on the index \S+.*no other index is asked/, "$how: says so" or diag $app->stderr;
    }
};

subtest 'an index that cannot be read fails the run' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror 'http://127.0.0.1:1/';\nmirror '$cpan';\nrequires 'Caravan::Test::Pinned';\n");
    $app->run("install");
    isnt $app->exit_code, 0, "CPAN has it, but the index ahead of it might too";
    like $app->stderr, qr/the index http:\/\/127\.0\.0\.1:1 can't be read/ or diag $app->stderr;

    # an index that's up and lacks it: on to the next
    $app->write_cpanfile("mirror '$corp/';\nmirror '$cpan';\nrequires 'Caravan::Test::Pinned';\n");
    $app->run_ok("install");
};

subtest 'caravan.toml is checked' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Pinned';\n");
    my $fails = sub {
        my($toml, $re, $name) = @_;
        $app->write_file('caravan.toml', $toml);
        $app->run("install");
        is $app->exit_code, 2, $name;
        like $app->stderr, $re, $name or diag $app->stderr;
    };
    $fails->(qq{[[index]]\nname = "a"\nurl = "$corp/"\n\n[[index]]\nname = "a"\nurl = "$proxy/"\n}, qr/caravan\.toml:6: index entry a: the name is already the index on line 2/, "a name twice");
    $fails->(qq{[[index]]\nname = "a"\nurl = "$corp/"\ndefault = true\n\n[[index]]\nname = "b"\nurl = "$proxy/"\ndefault = true\n}, qr/caravan\.toml:7: .*a on line 2 is the default index already/, "two defaults");
    $fails->(qq{[[index]]\nname = "a"\nurl = "$corp/"\n\n[sources]\n"Foo" = { index = "b" }\n}, qr/caravan\.toml:\d+: sources: Foo names the index "b", which isn't an \[\[index\]\] here/, "a source naming no index");
    (my $login = "$corp/") =~ s{http://}{http://alice:s3cret\@};
    $fails->(qq{[[index]]\nname = "a"\nurl = "$login"\n}, qr/caravan\.toml:3: .*\.netrc/, "a login in the url");
    unlike $app->stderr, qr/s3cret/, "not shown";
    $fails->("[install]\nmirror-only = true\n", qr/install\.mirror-only is gone: make the mirror the default index/, "mirror-only");
};

# what the review of the model found (PER-239)
my $sentinel_dir = Path::Tiny->tempdir;
my $sentinel = $sentinel_dir->child('ran');
{
    # a release whose Makefile.PL leaves a file behind: whether its code ran
    my $path = $corp_web->release('Caravan-Test-Sentinel', '1.0');
    my $tar = Archive::Tar->new;
    $tar->add_data("Caravan-Test-Sentinel-1.0/Makefile.PL", qq{open my \$f, ">>", "$sentinel"; close \$f;\nuse ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Sentinel", VERSION => "1.0");\n});
    $tar->add_data("Caravan-Test-Sentinel-1.0/lib/Caravan/Test/Sentinel.pm", qq{package Caravan::Test::Sentinel;\nour \$VERSION = "1.0";\n1;\n});
    $tar->write("$corp_web->{dir}/cpan.metacpan.org/authors/id/$path", COMPRESS_GZIP) or die $tar->error;
}

subtest '--frozen refuses an archive without its hash before running it' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Caravan::Test::Sentinel';\n");
    $app->run_ok("install", "--default-index", $cpan);
    ok -e $sentinel, "its Makefile.PL ran on the install";
    $sentinel->remove;
    $app->dir->child($_)->remove_tree({ safe => 0 }) for 'local', '.state';
    my $lock = $app->dir->child('cpanfile.snapshot.sha256');
    $lock->spew(join "", grep !/Caravan-Test-Sentinel/, $lock->lines);
    $app->run("install", "--frozen", "--default-index", $cpan);
    isnt $app->exit_code, 0, "refused";
    like $app->stderr, qr/Caravan-Test-Sentinel-1\.0\.tar\.gz has no hash in cpanfile\.snapshot\.sha256/ or diag $app->stderr;
    ok !-e $sentinel, "and its Makefile.PL never ran";
};

subtest "a build of another index's release doesn't stand in for an owned module" => sub {
    my $home = Path::Tiny->tempdir;
    # another project builds CPAN's Shared 1.4 into the shared artifact repository
    my $other = cli(clean => 1);
    $other->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Shared';\n");
    $other->cmd_ok("env", "CARAVAN_HOME=$home", $caravan, "install");
    is $version->($other, 'Caravan::Test::Shared'), "1.4";
    # here the corp index owns Shared, at 1.2
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nmirror '$cpan';\nrequires 'Caravan::Test::Shared', '1.3';\n");
    $app->cmd("env", "CARAVAN_HOME=$home", $caravan, "install");
    isnt $app->exit_code, 0, "the cached 1.4 isn't taken";
    like $app->stderr, qr/that index lists Caravan::Test::Shared/ or diag $app->stderr;
};

subtest 'a pinned module the index lacks: nothing public is asked' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Pinned', '>= 1.0', mirror => '$corp/';\n");
    $net_seen->spew("");
    $app->cmd(@offline, $caravan, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/Caravan::Test::Pinned isn't on the index \Q$corp\E/ or diag $app->stderr;
    is_deeply $public->(), [], "no cpanmetadb or MetaCPAN" or diag @{$public->()};
};

subtest 'a developer release is asked of MetaCPAN only for what CPAN owns' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Caravan::Test::Corp', dev => 1;\n");
    $net_seen->spew("");
    $app->cmd_ok(@offline, $caravan, "install");
    is_deeply $public->(), [], "the corp index owns it: MetaCPAN isn't asked" or diag @{$public->()};
    is $version->($app, 'Caravan::Test::Corp'), "1.0";
};

subtest 'a broken line on an index is an error, not absence' => sub {
    my $bad = Path::Tiny->tempdir;
    $bad->child('modules')->mkpath;
    # with a good line too: an index of only broken ones is no index at all (below)
    my $text = "File: 02packages.details.txt\nLine-Count: 3\n\n" . sprintf("%-40s %s  %s\n", 'Caravan::Test::Public', '1.0', '../bad.tar.gz') . "Caravan::Test::Pinned 1.0\nCaravan::Test::Other 1.0 C/CA/CARAVANTEST/Caravan-Test-Other-1.0.tar.gz\n";
    gzip \$text => $bad->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
    my $app = cli(clean => 1);
    for my $m ('Caravan::Test::Public', 'Caravan::Test::Pinned') {
        $app->write_cpanfile("mirror 'file://$bad';\nmirror '$cpan';\nrequires '$m';\n");
        $app->run("install");
        isnt $app->exit_code, 0, "$m: CPAN's isn't taken";
        like $app->stderr, qr/line for \Q$m\E/ or diag $app->stderr;
    }
};

subtest 'list --outdated for modules pinned to their index: nothing public' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Corp', mirror => '$corp/';\n");
    $app->run_ok("install");
    $net_seen->spew("");
    $app->cmd(@offline, $caravan, "list", "--outdated", "--dev");
    is $app->exit_code, 0 or diag $app->stderr;
    is_deeply $public->(), [], "no CPAN index, cpanmetadb or MetaCPAN" or diag @{$public->()};
};

subtest 'caravan add restores both files when the indexes conflict' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Corp', mirror => '$corp/';\n");
    $app->write_file('caravan.toml', qq{[[index]]\nname = "other"\nurl = "$proxy/"\nexplicit = true\n\n[sources]\n"Caravan::Test::Corp" = { index = "other" }\n});
    my %before = map { $_ => $app->dir->child($_)->slurp_raw } 'cpanfile', 'caravan.toml';
    $app->run("add", "-i", "$archives/", "Caravan::Test::Pinned");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/Caravan::Test::Corp/ or diag $app->stderr;
    is $app->dir->child($_)->slurp_raw, $before{$_}, "$_ as it was" for 'cpanfile', 'caravan.toml';
};

subtest 'a relative index directory is taken from where caravan runs' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Corp';\n");
    my $sub = $app->dir->child('sub');
    $sub->mkpath;
    system("cp", "-R", "$corp_web->{dir}/cpan.metacpan.org", "$sub/pan") == 0 or die;
    $app->run_in_dir('sub', "install", "-i", "pan");
    is $app->exit_code, 0, "-i pan from sub/" or diag $app->stderr;
};

subtest 'traces keep an index login out' => sub {
    (my $login = "$corp/") =~ s{http://}{http://alice:s3cret\@};
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Corp';\n");
    $app->cmd("env", "CARAVAN_TRACE=1", $caravan, "install", "-i", $login);
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->stderr, qr/s3cret/, "not in a trace line";
    like $app->stderr, qr/alice:\*\*\*\*\*\@/, "masked";
};

subtest 'caravan tool install with an index of its own: the name stays private' => sub {
    my $app = cli(clean => 1);
    $net_seen->spew("");
    $app->cmd(@offline, "CARAVAN_HOME=" . $app->dir->child('home'), $caravan, "tool", "install", "--default-index", "$corp/", "corptool");
    is_deeply [grep /cpanmetadb/, @{$public->()}], [], "cpanmetadb isn't asked" or diag @{$public->()};
};

subtest "caravan diff fetches an old release from the index it's pinned to" => sub {
    plan skip_all => "no git" unless `git --version` =~ /git/;
    my $app = cli(clean => 1);
    my @git = ("git", "-C", $app->dir->stringify, "-c", "user.name=t", "-c", "user.email=t\@t");
    $app->write_file('caravan.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\nexplicit = true\n\n[sources]\n"Caravan::Test::Corp" = { index = "corp" }\n});
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Corp';\n");
    $app->run_ok("install");
    system(@git, "init", "-q") == 0 && system(@git, "add", "cpanfile", "cpanfile.snapshot") == 0 && system(@git, "commit", "-qm", "one") == 0 or die;
    $corp_web->release('Caravan-Test-Corp', '2.0');
    $app->dir->child('.state/cache/sources')->remove_tree({ safe => 0 });
    $app->run_ok("update");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Corp-2\.0$/m;
    $app->dir->child('.state/cache/dists')->remove_tree({ safe => 0 });
    $asked->($corp_seen, 1);
    $app->run_ok("diff");
    like $app->stdout, qr/^Caravan-Test-Corp 1\.0 -> 2\.0: no changelog$/m, "both archives read" or diag $app->stdout, $app->stderr;
    ok +(grep /Caravan-Test-Corp-1\.0\.tar\.gz$/, @{$asked->($corp_seen)}), "the old one from the corp index";
};

# a package index in a directory: its 02packages rows ([package, version, path])
sub pan {
    my($dir, @rows) = @_;
    my $text = "File: 02packages.details.txt\nLine-Count: " . @rows . "\n\n" . join "", map sprintf("%-40s %s  %s\n", @$_), @rows;
    $dir->child('modules')->mkpath;
    gzip \$text => $dir->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
}
# an archive with these files, at a PAUSE path under $root
sub tarball {
    my($root, $path, %files) = @_;
    my $tar = Archive::Tar->new;
    $tar->add_data($_, $files{$_}) for sort keys %files;
    my $f = Path::Tiny::path("$root/authors/id/$path");
    $f->parent->mkpath;
    $tar->write("$f", COMPRESS_GZIP) or die $tar->error;
}
my $snapshot_paths = sub { [ $_[0]->dir->child('cpanfile.snapshot')->slurp =~ /^    pathname: (\S+)$/mg ] };

my $probe_ran = $sentinel_dir->child('probe');
{
    # Probe's module leaves a file behind when it's loaded; Loader's Makefile.PL loads it
    my $root = "$corp_web->{dir}/cpan.metacpan.org";
    my $probe = $corp_web->release('Caravan-Test-Probe', '1.0');
    tarball($root, $probe,
        "Caravan-Test-Probe-1.0/Makefile.PL" => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Probe", VERSION => "1.0");\n},
        "Caravan-Test-Probe-1.0/lib/Caravan/Test/Probe.pm" => qq{package Caravan::Test::Probe;\nour \$VERSION = "1.0";\nopen my \$f, ">>", "$probe_ran"; close \$f;\n1;\n});
    my $loader = $corp_web->release('Caravan-Test-Loader', '1.0');
    tarball($root, $loader,
        "Caravan-Test-Loader-1.0/META.json" => qq({"name":"Caravan-Test-Loader","version":"1.0","abstract":"t","author":["t"],"license":["perl_5"],"dynamic_config":0,"release_status":"stable","meta-spec":{"version":2},"prereqs":{"configure":{"requires":{"Caravan::Test::Probe":"0","ExtUtils::MakeMaker":"0"}}}}),
        "Caravan-Test-Loader-1.0/Makefile.PL" => qq{require Caravan::Test::Probe;\nuse ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Loader", VERSION => "1.0", CONFIGURE_REQUIRES => { "Caravan::Test::Probe" => 0 });\n},
        "Caravan-Test-Loader-1.0/lib/Caravan/Test/Loader.pm" => qq{package Caravan::Test::Loader;\nour \$VERSION = "1.0";\n1;\n});
}

subtest "--frozen checks a cached build against the lock before a build runs its code" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Caravan::Test::Loader';\n");
    $app->run_ok("install", "--default-index", $cpan);
    ok -e $probe_ran, "Loader's Makefile.PL loaded Probe";
    $probe_ran->remove;
    # Probe stays built; Loader is built again, with Probe on its PERL5LIB
    $app->dir->child('local')->remove_tree({ safe => 0 });
    $_->remove_tree({ safe => 0 }) for grep $_->basename eq 'Caravan-Test-Loader-1.0', map Path::Tiny::path($_), split /\n/, `find '@{[ $app->dir->child('.state') ]}' -type d -name 'Caravan-Test-Loader-1.0'`;
    my $lock = $app->dir->child('cpanfile.snapshot.sha256');
    $lock->spew(join "", grep !/Caravan-Test-Probe/, $lock->lines);
    $app->run("install", "--frozen", "--default-index", $cpan);
    isnt $app->exit_code, 0, "refused";
    like $app->stderr, qr/Caravan-Test-Probe-1\.0\.tar\.gz has no hash in cpanfile\.snapshot\.sha256/ or diag $app->stderr;
    unlike $app->stderr, qr/couldn't be fetched|Failed to fetch/, "not called a failed download";
    ok !-e $probe_ran, "Probe's cached build never ran";
};

subtest "a cached build from another archive is replaced by one from the locked archive" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Caravan::Test::Loader';\n");
    $app->run_ok("install", "--default-index", $cpan);
    my $find = sub { map Path::Tiny::path($_), grep length, split /\n/, `find '@{[ $app->dir->child('.state') ]}' -type d -name '$_[0]'` };
    my($probe) = grep -f "$_/blib/meta/install.json", $find->('Caravan-Test-Probe-1.0');
    ok $probe, "Probe is built" or return;
    # the cached Probe now says it's from other bytes, and its code is another's
    my $bad = $sentinel_dir->child('bad-probe');
    my $json = $probe->child('blib/meta/install.json');
    (my $j = $json->slurp) =~ s/"sha256"\s*:\s*"[0-9a-f]+"/"sha256":"@{[ '0' x 64 ]}"/ or die "no sha256 in $json";
    $json->spew($j);
    $probe->child('blib/lib/Caravan/Test/Probe.pm')->spew(qq{package Caravan::Test::Probe;\nour \$VERSION = "1.0";\nopen my \$f, ">>", "$bad"; close \$f;\n1;\n});
    $probe_ran->remove;
    $app->dir->child('local')->remove_tree({ safe => 0 });
    $_->remove_tree({ safe => 0 }) for $find->('Caravan-Test-Loader-1.0');
    $app->run("install", "--frozen", "--default-index", $cpan);
    is $app->exit_code, 0, "built again from the locked archive" or diag $app->stderr;
    ok !-e $bad, "the cached build's code never ran";
    ok -e $probe_ran, "the rebuilt Probe's did";
    my $lock = $app->dir->child('cpanfile.snapshot.sha256')->slurp;
    my($want) = $lock =~ /^([0-9a-f]{64})\s+\S*Caravan-Test-Probe-1\.0\.tar\.gz$/m or $lock =~ /Caravan-Test-Probe-1\.0\.tar\.gz\S*\s+([0-9a-f]{64})/;
    like $json->slurp, qr/\Q$want\E/, "and it replaced the cached one in the store" or diag $lock;
};

subtest "a cached build by another PAUSE author doesn't stand in, at any version" => sub {
    # another index has Shared 1.2 under OTHER: the same name and version, another archive
    my $other_pan = Path::Tiny->tempdir;
    my $mine = "C/CA/CARAVANTEST/Caravan-Test-Shared-1.2.tar.gz";
    Path::Tiny::path("$other_pan/authors/id/O/OT/OTHER")->mkpath;
    Path::Tiny::path("$corp_web->{dir}/cpan.metacpan.org/authors/id/$mine")->copy("$other_pan/authors/id/O/OT/OTHER/Caravan-Test-Shared-1.2.tar.gz");
    pan($other_pan, ['Caravan::Test::Shared', '1.2', 'O/OT/OTHER/Caravan-Test-Shared-1.2.tar.gz']);
    my $home = Path::Tiny->tempdir;
    my $other = cli(clean => 1);
    $other->write_cpanfile("mirror 'file://$other_pan';\nrequires 'Caravan::Test::Shared';\n");
    $other->cmd_ok("env", "CARAVAN_HOME=$home", $caravan, "install", "--default-index", $cpan);
    is_deeply $snapshot_paths->($other), ['O/OT/OTHER/Caravan-Test-Shared-1.2.tar.gz'];
    # here the corp index owns Shared: its own 1.2 is built, not OTHER's
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Caravan::Test::Shared', '1.2';\n");
    $asked->($corp_seen, 1);
    $app->cmd_ok("env", "CARAVAN_HOME=$home", $caravan, "install", "--default-index", $cpan);
    is_deeply $snapshot_paths->($app), [$mine], "the owner's archive" or diag $app->dir->child('cpanfile.snapshot')->slurp;
    ok +(grep m{/\Q$mine\E$}, @{$asked->($corp_seen)}), "downloaded from the corp index";

    # caravan update: the snapshot has Upd 1.0, the private index 1.2, and a build of public
    # CPAN's 1.4 by the same author is cached; the update takes the index's 1.2
    my $priv = Caravan::Test::Web->new;
    $priv->release('Caravan-Test-Upd', '1.0');
    my $owned = cli(clean => 1);
    $owned->write_cpanfile("mirror '@{[ $priv->mirror ]}';\nmirror '$cpan';\nrequires 'Caravan::Test::Upd';\n");
    $owned->cmd_ok("env", "CARAVAN_HOME=$home", $caravan, "install");
    $priv->release('Caravan-Test-Upd', '1.2');
    $web->release('Caravan-Test-Upd', '1.4');
    my $public = cli(clean => 1);
    $public->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Upd';\n");
    $public->cmd_ok("env", "CARAVAN_HOME=$home", $caravan, "install");
    like $public->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Upd-1\.4$/m;
    $owned->cmd_ok("env", "CARAVAN_HOME=$home", $caravan, "update", "Caravan::Test::Upd");
    like $owned->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Upd-1\.2$/m, "the release the private index lists" or diag $owned->dir->child('cpanfile.snapshot')->slurp;
};

subtest "a cold --frozen install doesn't ask the indexes, even for dev => 1" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Caravan::Test::Corp';\nrequires 'Caravan::Test::Pinned';\n");
    $app->run_ok("install", "--default-index", $cpan);
    $web->dev_release('Caravan-Test-Pinned', '2.0-TRIAL');
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Caravan::Test::Corp';\nrequires 'Caravan::Test::Pinned', dev => 1;\n");
    $app->dir->child($_)->remove_tree({ safe => 0 }) for 'local', '.state';
    $asked->($corp_seen, 1);
    $app->run_ok("install", "--frozen", "--default-index", $cpan);
    is $version->($app, 'Caravan::Test::Pinned'), "1.0", "the snapshot's release, not the TRIAL";
    is_deeply [grep m{/modules/}, @{$asked->($corp_seen)}], [], "no 02packages asked of the corp index";
};

subtest 'an index with no line that lists a release is no index' => sub {
    my $bad = Path::Tiny->tempdir;
    pan($bad);
    $bad->child('modules/02packages.details.txt.gz')->remove;
    for my $line ("Caravan::Test::Pinned 1.0", "Caravan::Test::Pinned 1.0 ../bad.tar.gz") {
        my $text = "File: 02packages.details.txt\n\n$line\n";
        gzip \$text => $bad->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
        my $app = cli(clean => 1);
        $app->write_cpanfile("mirror 'file://$bad';\nmirror '$cpan';\nrequires 'Caravan::Test::Public';\n");
        $app->run("install");
        isnt $app->exit_code, 0, "$line: the index isn't passed over";
        like $app->stderr, qr/has no packages/ or diag $app->stderr;
    }
};

subtest 'list --outdated goes by the pinned package of a dist' => sub {
    # Duo's dist has Duo and Duo::Helper; the corp index has it at 1.0, public CPAN at 2.0
    my $duo_pan = Path::Tiny->tempdir;
    my $path = 'C/CA/CARAVANTEST/Caravan-Test-Duo-1.0.tar.gz';
    tarball($duo_pan, $path,
        "Caravan-Test-Duo-1.0/Makefile.PL" => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Duo", VERSION => "1.0");\n},
        "Caravan-Test-Duo-1.0/lib/Caravan/Test/Duo.pm" => qq{package Caravan::Test::Duo;\nour \$VERSION = "1.0";\n1;\n},
        "Caravan-Test-Duo-1.0/lib/Caravan/Test/Duo/Helper.pm" => qq{package Caravan::Test::Duo::Helper;\nour \$VERSION = "1.0";\n1;\n});
    pan($duo_pan, ['Caravan::Test::Duo', '1.0', $path], ['Caravan::Test::Duo::Helper', '1.0', $path]);
    $web->release('Caravan-Test-Duo', '2.0');
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Duo::Helper', mirror => 'file://$duo_pan';\n");
    $app->run_ok("install");
    $app->run("list", "--outdated");
    is $app->exit_code, 0, "public CPAN's Duo 2.0 isn't this dist's" or diag $app->stdout, $app->stderr;
    unlike $app->stdout, qr/2\.0/;
};

subtest "a dist with [sources]' pin downloads from that index" => sub {
    my $app = cli(clean => 1);
    $app->write_file('caravan.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\nexplicit = true\n\n[sources]\n"Caravan::Test::Corp" = { index = "corp" }\n});
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Corp', dist => 'CARAVANTEST/Caravan-Test-Corp-1.0.tar.gz';\n");
    $asked->($corp_seen, 1);
    $app->run_ok("install");
    is_deeply $tarballs->($asked->($corp_seen)), ['Caravan-Test-Corp-1.0.tar.gz'], "from the corp index";
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Corp', dist => 'CARAVANTEST/Caravan-Test-Corp-1.0.tar.gz', mirror => '$proxy/';\n");
    $app->run("install");
    is $app->exit_code, 2, "a dist's mirror elsewhere is a conflict";
    like $app->stderr, qr/Caravan::Test::Corp is pinned to two indexes/ or diag $app->stderr;
};

subtest 'the main CLI fails when an index it asks can\'t be read' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Pinned';\n");
    $app->run_ok("install", "--default-index", $cpan);
    # no index configured: CPAN's, as it always was
    $app->cmd(@offline, $caravan, "list", "--outdated");
    isnt $app->exit_code, 0, "not every dist is the latest";
    unlike $app->stdout, qr/is the latest/;
    like $app->stderr, qr/can't load the CPAN index/ or diag $app->stderr;
    # a configured one that can't be read is named
    $app->cmd(@offline, $caravan, "list", "--outdated", "--index", "http://127.0.0.1:1/");
    isnt $app->exit_code, 0;
    unlike $app->stdout, qr/is the latest/;
    like $app->stderr, qr{can't be read: http://127\.0\.0\.1:1/modules/} or diag $app->stderr;
};

subtest 'command line index options' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Pinned';\n");
    $app->run("install", "-i", "--frozen");
    is $app->exit_code, 2, "-i doesn't take the next option";
    like $app->stderr, qr/-i needs an index URL \(or a directory\), not the option --frozen/;
    $app->run("install", "-i", "--default-index=https://alice:FAKEPASS\@pan.example/?token=FAKEQUERY");
    is $app->exit_code, 2;
    like $app->stderr, qr/not the option --default-index;/;
    unlike $app->stderr, qr/FAKE/, "the option's value isn't shown";
    $app->run("lib", "install", "-i", "--cooldown", "7d", "Foo");
    is $app->exit_code, 2, "-i before another option's value";
    like $app->stderr, qr/-i needs an index URL \(or a directory\), not the option --cooldown/ or diag $app->stderr;
    $app->run("install", "--default-index", "--", "x");
    is $app->exit_code, 2, "nor --";
    $app->run("install", "--default-index", "$proxy/?token=FAKE1", "--default-index", "$corp/?token=FAKE2");
    is $app->exit_code, 2;
    unlike $app->stderr, qr/FAKE/, "a query is masked" or diag $app->stderr;
    for my $cmd (["lib", "install"], ["tool", "install"]) {
        for my $flag ("--mirror", "--mirror-only") {
            $app->run(@$cmd, $flag, ($flag eq '--mirror' ? "$corp/" : ()), "Foo");
            is $app->exit_code, 2, "@$cmd $flag";
            like $app->stderr, qr/caravan \Q@$cmd $flag\E is gone: -i URL \(--index\)/, "@$cmd $flag: what replaces it" or diag $app->stderr;
        }
    }
    # a relative file:// index, from where caravan runs
    my $sub = $app->dir->child('sub');
    $sub->mkpath;
    system("cp", "-R", "$corp_web->{dir}/cpan.metacpan.org", "$sub/pan") == 0 or die;
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Corp';\n");
    $app->run_in_dir('sub', "install", "-i=file://pan");
    is $app->exit_code, 0, "-i=file://pan from sub/" or diag $app->stderr;
};


subtest 'with no index configured, the hosts are the ones they always were' => sub {
    my $hosts = sub { my %s; [ grep !$s{$_}++, map m{^(?:CONNECT|GET) (?:https?://)?([^/:\s]+)}, @{$public->()} ] };
    # a project: cpanmetadb, MetaCPAN, then cpan.metacpan.org's 02packages
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Pinned';\n");
    $net_seen->spew("");
    $app->cmd(@offline, $caravan, "install");
    isnt $app->exit_code, 0;
    ok +(grep $_ eq 'cpan.metacpan.org', @{$hosts->()}), "the project's 02packages from cpan.metacpan.org" or diag explain $hosts->();
    ok !(grep $_ eq 'www.cpan.org', @{$hosts->()}), "not www.cpan.org" or diag explain $hosts->();
    unlike $app->stderr, qr/the index \S+ can't be read/, "no index error: none is configured" or diag $app->stderr;

    # a snapshot's archive: cpan.metacpan.org, then www.cpan.org; no BackPAN
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Pinned';\n");
    $app->run_ok("install");
    $app->write_cpanfile("requires 'Caravan::Test::Pinned';\n");
    $app->dir->child($_)->remove_tree({ safe => 0 }) for 'local', '.state';
    $net_seen->spew("");
    $app->cmd(@offline, $caravan, "install", "--frozen");
    isnt $app->exit_code, 0;
    is_deeply [grep /cpan|backpan/, @{$hosts->()}], ['cpan.metacpan.org', 'www.cpan.org'], "the archive's hosts in master's order" or diag explain $hosts->();

    # caravan lib install: www.cpan.org
    my $lib = Path::Tiny->tempdir;
    $net_seen->spew("");
    $app->cmd(@offline, $caravan, "lib", "install", "-L", "$lib", "Caravan::Test::Pinned");
    ok +(grep $_ eq 'www.cpan.org', @{$hosts->()}), "lib install's 02packages from www.cpan.org" or diag explain $hosts->();
    ok !(grep $_ eq 'backpan.perl.org', @{$hosts->()}), "no BackPAN" or diag explain $hosts->();
};

subtest "a cached build from before hashes were recorded stays turned down through its rebuild" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Caravan::Test::Loader';\n");
    $app->run_ok("install", "--default-index", $cpan);
    my $find = sub { map Path::Tiny::path($_), grep length, split /\n/, `find '@{[ $app->dir->child('.state') ]}' -type d -name '$_[0]'` };
    my($probe) = grep -f "$_/blib/meta/install.json", $find->('Caravan-Test-Probe-1.0');
    ok $probe, "Probe is built" or return;
    my $bad = $sentinel_dir->child('legacy-probe');
    my $json = $probe->child('blib/meta/install.json');
    (my $j = $json->slurp) =~ s/,\s*"sha256"\s*:\s*"[0-9a-f]+"|"sha256"\s*:\s*"[0-9a-f]+"\s*,?// or die "no sha256 in $json";
    $json->spew($j);
    $probe->child('blib/lib/Caravan/Test/Probe.pm')->spew(qq{package Caravan::Test::Probe;\nour \$VERSION = "1.0";\nopen my \$f, ">>", "$bad"; close \$f;\n1;\n});
    $probe_ran->remove if -e $probe_ran;
    $app->dir->child('local')->remove_tree({ safe => 0 });
    $_->remove_tree({ safe => 0 }) for $find->('Caravan-Test-Loader-1.0');
    # a cold download cache: nothing to check the old build by
    $_->remove for grep length, map Path::Tiny::path($_), split /\n/, `find '@{[ $app->dir->child('.state') ]}' -type f -name 'Caravan-Test-Probe-1.0.tar.gz'`;
    $app->run("install", "--frozen", "--default-index", $cpan);
    is $app->exit_code, 0, "built again from the locked archive" or diag $app->stderr;
    ok !-e $bad, "the old build's code never ran";
    ok -e $probe_ran, "the rebuilt Probe's did";
    like $json->slurp, qr/"sha256"/, "and it replaced the old one in the store";
};

subtest "a URL's query is masked in what a failed download says, and in build.log" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Gone', url => 'http://127.0.0.1:1/Caravan-Test-Gone-1.0.tar.gz?token=QSECRET';\n");
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/Caravan-Test-Gone-1\.0\.tar\.gz/, "the download is named" or diag $app->stderr;
    unlike $app->stderr . $app->stdout, qr/QSECRET/, "not its query" or diag $app->stderr;
    my @logs = grep length, split /\n/, `find '@{[ $app->dir->child('.state') ]}' -name build.log -type f`;
    ok @logs, "a build.log";
    unlike Path::Tiny::path($_)->slurp, qr/QSECRET/, "nor $_" for @logs;
};

subtest "a URL's query stays out of a successful download's file name" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Corp', url => '$corp/authors/id/C/CA/CARAVANTEST/Caravan-Test-Corp-1.0.tar.gz?token=QSECRET';\n");
    $app->run("install");
    is $app->exit_code, 0, "installed" or diag $app->stderr;
    unlike $app->stderr . $app->stdout, qr/QSECRET/, "no query in the output" or diag $app->stderr;
    my @logs = grep length, split /\n/, `find '@{[ $app->dir->child('.state') ]}' -name build.log -type f`;
    ok @logs, "a build.log";
    for (@logs) {
        my $log = Path::Tiny::path($_)->slurp;
        unlike $log, qr/QSECRET/, "nor $_";
        like $log, qr/Unpacking Caravan-Test-Corp-1\.0\.tar\.gz$/m, "Unpacking the file by its name" if $log =~ /Unpacking/;
    }
};

subtest "--cached contacts nothing, not even a module's own mirror" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Corp', mirror => '$corp/';\n");
    $app->run_ok("install");
    $app->run_ok("package");
    my $remote = cli(clean => 1);
    $app->dir->child($_)->copy($remote->dir->child($_)) for grep -e $app->dir->child($_), qw(cpanfile cpanfile.snapshot cpanfile.snapshot.sha256);
    system("cp", "-R", $app->dir->child("vendor")->stringify, $remote->dir->stringify) == 0 or die;
    $asked->($corp_seen, 1);
    $net_seen->spew("");
    $remote->cmd(@offline, $caravan, "install", "--frozen", "--cached");
    is $remote->exit_code, 0, "installed from vendor/cache" or diag $remote->stderr;
    is_deeply $asked->($corp_seen), [], "the module's mirror wasn't asked";
    is_deeply $public->(), [], "nor anything else" or diag @{$public->()};
};

# a dist on a directory index whose main package has a version and whose other has none
my $uno_pan = Path::Tiny->tempdir;
my $uno = sub {
    my $v = shift;
    my $path = "C/CA/CARAVANTEST/Caravan-Test-Uno-$v.tar.gz";
    tarball($uno_pan, $path,
        "Caravan-Test-Uno-$v/Makefile.PL" => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Uno", VERSION => "$v");\n},
        "Caravan-Test-Uno-$v/lib/Caravan/Test/Uno.pm" => qq{package Caravan::Test::Uno;\nour \$VERSION = "$v";\n1;\n},
        "Caravan-Test-Uno-$v/lib/Caravan/Test/Uno/Helper.pm" => qq{package Caravan::Test::Uno::Helper;\n1;\n});
    pan($uno_pan, ['Caravan::Test::Uno', $v, $path], ['Caravan::Test::Uno::Helper', 'undef', $path]);
};

subtest "caravan update takes the pinned index's newer release when the pinned package has no version" => sub {
    $uno->('1.0');
    # public CPAN's Uno is another dist's, and newer
    $web->release('Caravan-Test-Uno', '3.0');
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Uno::Helper', mirror => 'file://$uno_pan';\n");
    $app->run_ok("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Uno-1\.0$/m;
    $uno->('2.0');
    $app->run_ok("update");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Uno-2\.0$/m, "a full update: the index's 2.0" or diag $app->dir->child('cpanfile.snapshot')->slurp, $app->stderr;
    $uno->('2.5');
    $app->run_ok("update", "Caravan::Test::Uno::Helper");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Uno-2\.5$/m, "named: the index's 2.5, not CPAN's 3.0" or diag $app->dir->child('cpanfile.snapshot')->slurp, $app->stdout, $app->stderr;
};

subtest "a private-only caravan update of a dist with a pinned package" => sub {
    my $trio_pan = Path::Tiny->tempdir;
    my $trio = sub {
        my $v = shift;
        my $path = "C/CA/CARAVANTEST/Caravan-Test-Trio-$v.tar.gz";
        tarball($trio_pan, $path,
            "Caravan-Test-Trio-$v/Makefile.PL" => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Trio", VERSION => "$v");\n},
            "Caravan-Test-Trio-$v/lib/Caravan/Test/Trio.pm" => qq{package Caravan::Test::Trio;\nour \$VERSION = "$v";\n1;\n},
            "Caravan-Test-Trio-$v/lib/Caravan/Test/Trio/Helper.pm" => qq{package Caravan::Test::Trio::Helper;\nour \$VERSION = "$v";\n1;\n});
        pan($trio_pan, ['Caravan::Test::Trio', $v, $path], ['Caravan::Test::Trio::Helper', $v, $path]);
    };
    $trio->('1.0');
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Trio::Helper', mirror => 'file://$trio_pan';\nrequires 'Caravan::Test::Public';\n");
    $net_seen->spew("");
    $app->cmd_ok(@offline, $caravan, "install", "--default-index", "$proxy/");
    $trio->('2.0');
    $app->cmd_ok(@offline, $caravan, "update", "--default-index", "$proxy/");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Trio-2\.0$/m, "the pinned index's 2.0" or diag $app->stderr;
    is_deeply $public->(), [], "nothing public" or diag @{$public->()};
};

subtest "a picked pinned module rebuilt after the lock turns its build down keeps its index" => sub {
    my $app = cli(clean => 1);
    # corp is asked for nothing but what's pinned to it: the default doesn't have them
    $app->write_file('caravan.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\nexplicit = true\n\n[sources]\n"Caravan::Test::Loader" = { index = "corp" }\n"Caravan::Test::Probe" = { index = "corp" }\n});
    $app->write_cpanfile("requires 'Caravan::Test::Loader';\n");
    $app->run_ok("install", "--default-index", $cpan);
    my $find = sub { map Path::Tiny::path($_), grep length, split /\n/, `find '@{[ $app->dir->child('.state') ]}' -name '$_[0]'` };
    my($probe) = grep -f "$_/blib/meta/install.json", $find->('Caravan-Test-Probe-1.0');
    ok $probe, "Probe is built" or return;
    my $json = $probe->child('blib/meta/install.json');
    (my $j = $json->slurp) =~ s/"sha256"\s*:\s*"[0-9a-f]+"/"sha256":"@{[ '0' x 64 ]}"/ or die "no sha256 in $json";
    $json->spew($j);
    $app->dir->child('local')->remove_tree({ safe => 0 });
    $_->remove_tree({ safe => 0 }) for grep -d, $find->('Caravan-Test-Loader-1.0');
    $_->remove for grep -f, $find->('Caravan-Test-Probe-1.0.tar.gz');
    $asked->($corp_seen, 1);
    $app->run("install", "--frozen", "--default-index", $cpan);
    is $app->exit_code, 0, "built again" or diag $app->stderr;
    ok +(grep /Caravan-Test-Probe-1\.0\.tar\.gz$/, @{$asked->($corp_seen)}), "from the index it's pinned to" or diag @{$asked->($corp_seen)};
};

subtest "a cached build of a dist => with its own mirror, turned down, comes from that mirror again" => sub {
    my $app = cli(clean => 1);
    # a pin elsewhere makes the install one from two indexes; the dists' mirror isn't one
    $app->write_file('caravan.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\nexplicit = true\n\n[sources]\n"Caravan::Test::Corp" = { index = "corp" }\n});
    $app->write_cpanfile("requires 'Caravan::Test::Corp';\n"
        . "requires 'Caravan::Test::Loader', dist => 'CARAVANTEST/Caravan-Test-Loader-1.0.tar.gz', mirror => '$proxy/';\n"
        . "requires 'Caravan::Test::Probe', dist => 'CARAVANTEST/Caravan-Test-Probe-1.0.tar.gz', mirror => '$proxy/';\n");
    # the proxy serves CPAN's copy; Loader and Probe are the corp web's
    system("cp", "-R", "$corp_web->{dir}/cpan.metacpan.org/authors/id/C/CA/CARAVANTEST/$_", "$web->{dir}/cpan.metacpan.org/authors/id/C/CA/CARAVANTEST/") == 0 or die for 'Caravan-Test-Loader-1.0.tar.gz', 'Caravan-Test-Probe-1.0.tar.gz';
    $app->run_ok("install", "--default-index", "$archives/");
    my $find = sub { map Path::Tiny::path($_), grep length, split /\n/, `find '@{[ $app->dir->child('.state') ]}' -name '$_[0]'` };
    my($probe) = grep -f "$_/blib/meta/install.json", $find->('Caravan-Test-Probe-1.0');
    ok $probe, "Probe is built" or return;
    my $json = $probe->child('blib/meta/install.json');
    (my $j = $json->slurp) =~ s/"sha256"\s*:\s*"[0-9a-f]+"/"sha256":"@{[ '0' x 64 ]}"/ or die "no sha256 in $json";
    $json->spew($j);
    $app->dir->child('local')->remove_tree({ safe => 0 });
    $_->remove_tree({ safe => 0 }) for grep -d, $find->('Caravan-Test-Loader-1.0');
    $_->remove for grep -f, $find->('Caravan-Test-Probe-1.0.tar.gz');
    $asked->($proxy_seen, 1);
    $asked->($archives_seen, 1);
    $app->run("install", "--frozen", "--default-index", "$archives/");
    is $app->exit_code, 0, "built again" or diag $app->stderr;
    ok +(grep /Caravan-Test-Probe-1\.0\.tar\.gz$/, @{$asked->($proxy_seen)}), "from the dist's mirror" or diag "proxy: @{$asked->($proxy_seen)}\ndefault: @{$asked->($archives_seen)}";
    is_deeply [grep /Caravan-Test-Probe/, @{$asked->($archives_seen)}], [], "not the default index";
};

subtest "a default index alone, without --frozen: a cached build is checked against the lock with the snapshot" => sub {
    # corp is the default index and the only one
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Loader';\n");
    $app->run_ok("install", "--default-index", "$corp/");
    my $find = sub { map Path::Tiny::path($_), grep length, split /\n/, `find '@{[ $app->dir->child('.state') ]}' -type d -name '$_[0]'` };
    my($probe) = grep -f "$_/blib/meta/install.json", $find->('Caravan-Test-Probe-1.0');
    ok $probe, "Probe is built" or return;
    my $json = $probe->child('blib/meta/install.json');
    (my $j = $json->slurp) =~ s/"sha256"\s*:\s*"[0-9a-f]+"/"sha256":"@{[ '0' x 64 ]}"/ or die "no sha256 in $json";
    $json->spew($j);
    # Probe stays built; Loader is built again, so the engine meets Probe's build
    $app->dir->child('local')->remove_tree({ safe => 0 });
    $_->remove_tree({ safe => 0 }) for $find->('Caravan-Test-Loader-1.0');
    $app->run("install", "--default-index", "$corp/");
    isnt $app->exit_code, 0, "the build isn't replaced: the project's check refuses it";
    like $app->stderr, qr/the artifact Caravan-Test-Probe-1\.0 was built from an archive with sha256 0{64}/ or diag $app->stderr;
};

subtest "caravan test-deps asks nothing of an explicit index nothing is pinned to" => sub {
    my $app = cli(clean => 1);
    $app->write_file('caravan.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\nexplicit = true\n});
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Caravan::Test::Pinned';\n");
    $asked->($corp_seen, 1);
    $app->run_ok("install");
    $app->run_ok("test-deps");
    is_deeply $asked->($corp_seen), [], "not asked" or diag @{$asked->($corp_seen)};
};

subtest "caravan tool upgrade --all passes -i on to each tool's upgrade" => sub {
    my $tools_pan = Path::Tiny->tempdir;
    my $release = sub {
        my $v = shift;
        my @rows;
        for my $n ('One', 'Two') {
            my $path = "C/CA/CARAVANTEST/Caravan-Test-Tool$n-$v.tar.gz";
            my $exe = "caravantool" . lc $n;
            tarball($tools_pan, $path,
                "Caravan-Test-Tool$n-$v/Makefile.PL" => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Tool$n", VERSION => "$v", EXE_FILES => ["bin/$exe"]);\n},
                "Caravan-Test-Tool$n-$v/lib/Caravan/Test/Tool$n.pm" => qq{package Caravan::Test::Tool$n;\nour \$VERSION = "$v";\n1;\n},
                "Caravan-Test-Tool$n-$v/bin/$exe" => qq{#!perl\nprint "$n $v\\n";\n});
            push @rows, ["Caravan::Test::Tool$n", $v, $path];
        }
        pan($tools_pan, @rows);
    };
    $release->('1.0');
    my($tools) = serve("$tools_pan");
    my $app = cli(clean => 1);
    my $home = $app->dir->child('home');
    $app->cmd_ok("env", "CARAVAN_HOME=$home", $caravan, "tool", "install", "-i", "$tools/", "--default-index", $cpan, "Caravan::Test::Tool$_") for 'One', 'Two';
    # the default index hasn't got them: each upgrade finds 1.1 on the -i index alone (a
    # new URL for it, whose 02packages nothing has cached)
    $release->('1.1');
    my($newer) = serve("$tools_pan");
    $app->cmd("env", "CARAVAN_HOME=$home", $caravan, "tool", "upgrade", "--all", "-i", "$newer/", "--default-index", $cpan);
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Upgraded Caravan-Test-Tool$_ 1\.0 -> 1\.1/m, "Tool$_" or diag $app->stderr for 'One', 'Two';
};

subtest "caravan audit --fix --force keeps a requirement's mirror => on the line it widens" => sub {
    my $vuln = Caravan::Test::Web->new;
    $vuln->release('Caravan-Test-Vuln', '1.0');
    my $url = $vuln->mirror . "/";
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Vuln', '== 1.0', mirror => '$url';\n");
    $app->run_ok("install");
    $vuln->release('Caravan-Test-Vuln', '2.0');
    my $feeds = Path::Tiny->tempdir;
    $feeds->child('release.json')->spew(qq({"meta": {"date": "2026-01-01"}, "dists": {"Caravan-Test-Vuln": {"advisories": [{"id": "CPANSA-Caravan-Test-Vuln-9001", "affected_versions": ["<=1.0"], "fixed_versions": [">=2.0"], "severity": "high", "description": "fixed in 2.0"}]}}}\n));
    $feeds->child('live.json')->spew("{}\n");
    # (the app's own cache: the fixture feeds don't replace the real ones elsewhere)
    local $ENV{CARAVAN_AUDIT_RELEASE_URL} = "file://" . $feeds->child('release.json');
    local $ENV{CARAVAN_AUDIT_FEED_URL} = "file://" . $feeds->child('live.json');
    delete local $ENV{CARAVAN_NO_AUDIT};
    $app->run("audit", "--fix", "--force");
    is $app->exit_code, 0, "fixed" or diag $app->stdout . $app->stderr;
    my $cf = $app->dir->child('cpanfile')->slurp;
    unlike $cf, qr/== 1\.0/, "the range is widened";
    like $cf, qr/^requires 'Caravan::Test::Vuln', .*mirror => '\Q$url\E';$/m, "the mirror stays" or diag $cf;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Vuln-2\.0$/m, "and the fix is taken from it";
};

# from cpm's 18_cpanfile_mirror.t: -i comes before the cpanfile's mirror, and a snapshot's
# archive comes from the cpanfile's mirror
subtest "-i before the cpanfile's mirror; a snapshot's archive from the cpanfile's mirror" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$proxy/';\nrequires 'Caravan::Test::Public';\n");
    $asked->($corp_seen, 1);
    $asked->($proxy_seen, 1);
    $app->run_ok("install", "-i", "$corp/");
    is_deeply $pinned->($app), ['Caravan-Test-Public-9.0'], "-i's release, not the cpanfile mirror's";
    is_deeply $tarballs->($asked->($corp_seen)), ['Caravan-Test-Public-9.0.tar.gz'], "downloaded from -i's index";
    is_deeply $tarballs->($asked->($proxy_seen)), [], "nothing from the cpanfile's mirror";

    $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$proxy/';\nrequires 'Caravan::Test::Pinned';\n");
    $app->write_file('cpanfile.snapshot', <<'___');
# carton snapshot format: version 1.0
DISTRIBUTIONS
  Caravan-Test-Pinned-1.0
    pathname: C/CA/CARAVANTEST/Caravan-Test-Pinned-1.0.tar.gz
    provides:
      Caravan::Test::Pinned 1.0
    requirements:
      ExtUtils::MakeMaker 0
___
    $asked->($proxy_seen, 1);
    $app->run_ok("install");
    is_deeply $pinned->($app), ['Caravan-Test-Pinned-1.0'];
    is_deeply $tarballs->($asked->($proxy_seen)), ['Caravan-Test-Pinned-1.0.tar.gz'], "the snapshot's archive from the cpanfile's mirror";
};

# from Carmel's t/mirror.t: a cpanfile's file: mirror of real CPAN releases serves what it lists.
# Carmel then failed a module the mirror lacks; the main CLI asks public CPAN for it, as it
# does for -i. (Public CPAN itself here: no CARAVAN_TEST_WEB, whose cpanmetadb has no package
# lookups.)
subtest "a cpanfile's file: mirror alone, then public CPAN for what it doesn't list" => sub {
    delete local $ENV{CARAVAN_TEST_WEB};
    my $app = cli(clean => 1);
    Caravan::Test::LibDir::cpan_index($app, "mirror",
        "File::Which 1.21 P/PL/PLICEASE/File-Which-1.21.tar.gz",
        "HTTP::Tiny 0.056 D/DA/DAGOLDEN/HTTP-Tiny-0.056.tar.gz",
        "HTTP::Tinyish 0.07 M/MI/MIYAGAWA/HTTP-Tinyish-0.07.tar.gz",
        "IPC::Run3 0.048 R/RJ/RJBS/IPC-Run3-0.048.tar.gz");
    my $m = $app->dir->child("mirror");
    $app->write_cpanfile("mirror 'file://$m';\nrequires 'HTTP::Tinyish';\n");
    $app->run_ok("install");
    my $snap = $app->dir->child('cpanfile.snapshot')->slurp;
    like $snap, qr{^  HTTP-Tinyish-0\.07\n    pathname: M/MI/MIYAGAWA/HTTP-Tinyish-0\.07\.tar\.gz$}m, "the mirror's HTTP::Tinyish, not CPAN's newer one";
    like $snap, qr{^  File-Which-1\.21$}m, "... and its dependencies' releases from the mirror";
    like $snap, qr{^  IPC-Run3-0\.048$}m;
    is $version->($app, 'HTTP::Tinyish'), "0.07", "exec loads it";

    # HTTP::Tinyish 0.07 needs HTTP::Tiny 0.054: with a perl floor whose core HTTP::Tiny is
    # older (5.14 has 0.012), the mirror's 0.056 is installed for it
    $app->write_cpanfile("mirror 'file://$m';\nrequires 'perl', '5.014';\nrequires 'HTTP::Tinyish';\n");
    $app->run_ok("install");
    $snap = $app->dir->child('cpanfile.snapshot')->slurp;
    like $snap, qr{^  HTTP-Tiny-0\.056\n    pathname: D/DA/DAGOLDEN/HTTP-Tiny-0\.056\.tar\.gz$}m, "requires 'perl', '5.014': the mirror's HTTP-Tiny-0.056 is pinned for HTTP::Tinyish";
    # or this perl's core HTTP::Tiny, when that's newer than the pin (core_over_pin.t)
    require Module::CoreList;
    my $core = $Module::CoreList::version{$]}{'HTTP::Tiny'};
    is $version->($app, 'HTTP::Tiny'), (version->parse($core) > version->parse("0.056") ? $core : "0.056"), "and exec loads the newer of the pin and core's";

    $app->write_cpanfile("mirror 'file://$m';\nrequires 'Class::Tiny';\n");
    $app->run("install");
    is $app->exit_code, 0, "a module the mirror doesn't list: installed from public CPAN (Carmel failed it)" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr{^    pathname: D/DA/DAGOLDEN/Class-Tiny-[\d.]+\.tar\.gz$}m, "... CPAN's Class::Tiny";
};

done_testing;

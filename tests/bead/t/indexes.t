# bead: package indexes (PER-239). A project's cpanfile `mirror` lines and bead.toml's
# [[index]] entries are asked in order before the default, public CPAN; the first that
# lists a module owns it at every version, and a version it can't satisfy fails naming it
# (cpanminus #703). A default index replaces public CPAN and all of its services. A module
# pinned to an index (`mirror =>`, [sources], an explicit index) comes from it alone.
# Downloads follow the index a release was found on. Each private index here is a
# recording HTTP server; with public CPAN replaced, a recording proxy that refuses
# everything stands in for the internet, so what it saw is what would have left the
# machine.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Bead::Test::Web;
use IO::Socket::INET;
use Path::Tiny ();
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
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

# public CPAN: Bead::Test::Web, read with BEAD_TEST_WEB
my $web = Bead::Test::Web->new;
$web->release('Bead-Test-Public', '1.0');
$web->release('Bead-Test-Shared', '1.4');
$web->release('Bead-Test-Pinned', '1.0');
local $ENV{BEAD_TEST_WEB} = $web->dir;
my $cpan = $web->mirror;

# pan.corp: the company's modules, a patched copy of Shared, and a Public newer than CPAN's
my $corp_web = Bead::Test::Web->new;
$corp_web->release('Bead-Test-Corp', '1.0');
$corp_web->release('Bead-Test-Shared', '1.2');
$corp_web->release('Bead-Test-Public', '9.0');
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
# no BEAD_TEST_WEB: https://www.cpan.org and the rest are the proxy's to refuse; the feeds
# over http, so the proxy sees their urls (and they're left out of what's counted)
my @offline = ("env", map(("-u", $_), qw(no_proxy http_proxy https_proxy all_proxy BEAD_TEST_WEB)),
    "HTTP_PROXY=$net", "HTTPS_PROXY=$net", "ALL_PROXY=$net", "NO_PROXY=127.0.0.1",
    "BEAD_AUDIT_RELEASE_URL=http://audit.invalid/release.json", "BEAD_AUDIT_FEED_URL=http://audit.invalid/feed.json");
my $public = sub { [ grep !m{^GET http://audit\.invalid/}, $net_seen->lines ] };

my $version = sub {
    my($app, $module) = @_;
    $app->cmd($bead, "exec", "perl", "-M$module", "-e", "print $module->VERSION");
    $app->stdout;
};
my $pinned = sub { [ $_[0]->dir->child('cpanfile.snapshot')->slurp =~ /^  (\S+)$/mg ] };

subtest 'a private index, then CPAN' => sub {
    for my $how ('cpanfile', 'bead.toml') {
        my $app = cli(clean => 1);
        if ($how eq 'cpanfile') {
            $app->write_cpanfile("mirror '$corp/';\nmirror '$cpan';\nrequires 'Bead::Test::Corp';\nrequires 'Bead::Test::Pinned';\n");
        } else {
            $app->write_cpanfile("mirror '$cpan';\nrequires 'Bead::Test::Corp';\nrequires 'Bead::Test::Pinned';\n");
            $app->write_file('bead.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\n});
        }
        $asked->($corp_seen, 1);
        $app->cmd_ok($bead, "install");
        is_deeply $pinned->($app), ['Bead-Test-Corp-1.0', 'Bead-Test-Pinned-1.0'], "$how: each from where it's listed";
        is_deeply $tarballs->($asked->($corp_seen)), ['Bead-Test-Corp-1.0.tar.gz'], "$how: the corp index serves its own archive, no other";
    }
};

subtest 'the first index that lists a module owns it' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nmirror '$cpan';\nrequires 'Bead::Test::Shared';\n");
    $app->cmd_ok($bead, "install");
    is $version->($app, 'Bead::Test::Shared'), "1.2", "the patched copy, not CPAN's newer 1.4";

    $app->write_cpanfile("mirror '$corp/';\nmirror '$cpan';\nrequires 'Bead::Test::Shared', '1.3';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "a version it hasn't got fails";
    like $app->stderr, qr/Bead::Test::Shared .*on the index \Q$corp\E .*: that index lists Bead::Test::Shared, so no later index or CPAN is asked for it/, "naming the index" or diag $app->stderr;
    is $version->($app, 'Bead::Test::Shared'), "1.2", "CPAN's 1.4 isn't taken";
};

subtest 'a default index replaces public CPAN' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Public';\nrequires 'perl', '5.008001';\n");
    $app->write_file('bead.toml', qq{[[index]]\nname = "cpan-proxy"\nurl = "$proxy/"\ndefault = true\n});
    $net_seen->spew("");
    $app->cmd_ok(@offline, "BEAD_COOLDOWN=1d", $bead, "install");
    is_deeply $public->(), [], "nothing public: no cpanmetadb, MetaCPAN or www.cpan.org" or diag @{$public->()};
    is $version->($app, 'Bead::Test::Public'), "1.0";

    $net_seen->spew("");
    $app->cmd(@offline, $bead, "update", 'Bead::Test::Public@0.5');
    isnt $app->exit_code, 0, "no history under it: an older release fails";
    like $app->stderr, qr/Bead::Test::Public .*on the index cpan-proxy \(\Q$proxy\E\/?\), which replaces public CPAN/, "naming the index" or diag $app->stderr;
    is_deeply $public->(), [], "update: nothing public" or diag @{$public->()};
};

subtest 'CI swaps public CPAN for a copy of it: --frozen' => sub {
    # resolved against CPAN and the team's index, with the hashes
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Bead::Test::Corp';\nrequires 'Bead::Test::Pinned';\n");
    # (public CPAN here is BEAD_TEST_WEB's, named as the default)
    $app->cmd_ok($bead, "install", "--default-index", $cpan);
    ok -e $app->dir->child('cpanfile.snapshot.sha256'), "the hashes";
    $app->dir->child($_)->remove_tree({ safe => 0 }) for 'local', '.state';

    # CI: the copy serves authors/id alone; the team's index its own archives
    $asked->($corp_seen, 1);
    $asked->($archives_seen, 1);
    $net_seen->spew("");
    $app->cmd_ok(@offline, $bead, "install", "--frozen", "--default-index", "$archives/");
    is_deeply $pinned->($app), ['Bead-Test-Corp-1.0', 'Bead-Test-Pinned-1.0'];
    is $version->($app, 'Bead::Test::Pinned'), "1.0";
    is_deeply $public->(), [], "nothing public" or diag @{$public->()};
    my @archives = @{$asked->($archives_seen)};
    is_deeply [grep !m{^/authors/id/}, @archives], [], "the copy: no 02packages, archives only" or diag @archives;
    ok +(grep /Bead-Test-Pinned-1\.0\.tar\.gz$/, @archives), "CPAN's dist from the copy" or diag "copy: @archives\ncorp: @{$asked->($corp_seen)}\n", $app->stderr;
    ok +(grep /Bead-Test-Corp-1\.0\.tar\.gz$/, @{$asked->($corp_seen)}), "the team's from the team's index";

    # the hashes are what says which index's archive it is
    $app->dir->child($_)->remove_tree({ safe => 0 }) for 'local', '.state';
    my $lock = $app->dir->child('cpanfile.snapshot.sha256');
    my $hashes = $lock->slurp;
    $lock->spew(join "", grep !/Bead-Test-Corp/, split /^/, $hashes);
    $app->cmd(@offline, $bead, "install", "--frozen", "--default-index", "$archives/");
    isnt $app->exit_code, 0, "an archive without its hash fails";
    like $app->stderr, qr/Bead-Test-Corp-1\.0\.tar\.gz has no hash in cpanfile\.snapshot\.sha256/ or diag $app->stderr;
    $lock->remove;
    $app->cmd(@offline, $bead, "install", "--frozen", "--default-index", "$archives/");
    isnt $app->exit_code, 0, "so does a missing cpanfile.snapshot.sha256";
    like $app->stderr, qr/There's no \S+cpanfile\.snapshot\.sha256, and with --frozen an install from more than one package index needs it/ or diag $app->stderr;
};

subtest 'the command line' => sub {
    my $lib = Path::Tiny->tempdir;
    my $app = cli(clean => 1);
    $app->cmd_ok($bead, "lib", "install", "-L", "$lib", "-i", "$corp/", "--default-index", $cpan, "Bead::Test::Corp", "Bead::Test::Pinned");
    ok -f "$lib/lib/perl5/Bead/Test/Corp.pm", "-i: the corp index's";
    ok -f "$lib/lib/perl5/Bead/Test/Pinned.pm", "then CPAN's";

    $lib = Path::Tiny->tempdir;
    $net_seen->spew("");
    $app->cmd_ok(@offline, $bead, "lib", "install", "-L", "$lib", "--default-index", "$proxy/", "Bead::Test::Pinned");
    ok -f "$lib/lib/perl5/Bead/Test/Pinned.pm", "--default-index: from it";
    is_deeply $public->(), [], "nothing public" or diag @{$public->()};

    $app->cmd($bead, "lib", "install", "-L", "$lib", "-i", "", "Bead::Test::Pinned");
    is $app->exit_code, 2, "an empty -i is an error";
    $app->cmd($bead, "lib", "install", "-L", "$lib", "--default-index", "$proxy/", "--default-index", "$corp/", "Bead::Test::Pinned");
    is $app->exit_code, 2, "so is a second --default-index";
};

subtest 'bead add -i saves the index' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Bead::Test::Pinned';\n");
    $app->write_file('bead.toml', "[install]\ntest = false\n");
    $app->cmd_ok($bead, "add", "-i", "$corp/", "Bead::Test::Corp");
    like $app->dir->child('bead.toml')->slurp, qr{\A\[install\]\ntest = false\n\n\[\[index\]\]\nname = "127\.0\.0\.1-\d+"\nurl = "\Q$corp\E/"\n\z}, "an [[index]] named by its host" or diag $app->dir->child('bead.toml')->slurp;
    like $app->dir->child('cpanfile')->slurp, qr/^requires 'Bead::Test::Corp';$/m;
    $app->cmd_ok($bead, "install");
    is_deeply $pinned->($app), ['Bead-Test-Corp-1.0', 'Bead-Test-Pinned-1.0'], "bead install then finds it there";

    # a failed add takes back both files
    my %before = map { $_ => $app->dir->child($_)->slurp } 'cpanfile';
    $app->dir->child('bead.toml')->remove;
    $app->cmd($bead, "add", "-i", "$corp/", "Bead::Test::Missing");
    isnt $app->exit_code, 0;
    is $app->dir->child('cpanfile')->slurp, $before{cpanfile}, "the cpanfile is restored";
    ok !-e $app->dir->child('bead.toml'), "and the bead.toml it wrote removed" or diag $app->stderr;

    (my $login = "$corp/") =~ s{http://}{http://alice:s3cret\@};
    $app->cmd($bead, "add", "-i", $login, "Bead::Test::Corp");
    isnt $app->exit_code, 0, "a login isn't saved";
    like $app->stderr, qr/\.netrc/ or diag $app->stderr;
    unlike $app->stderr, qr/s3cret/;
};

subtest 'a module pinned to an index comes from it alone' => sub {
    for my $how ('mirror =>', '[sources]') {
        my $app = cli(clean => 1);
        if ($how eq 'mirror =>') {
            $app->write_cpanfile("mirror '$cpan';\nrequires 'Bead::Test::Corp', mirror => '$corp/';\nrequires 'Bead::Test::Public';\n");
        } else {
            $app->write_cpanfile("mirror '$cpan';\nrequires 'Bead::Test::Corp';\nrequires 'Bead::Test::Public';\n");
            $app->write_file('bead.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\nexplicit = true\n\n[sources]\n"Bead::Test::Corp" = { index = "corp" }\n});
        }
        $app->cmd_ok($bead, "install");
        is $version->($app, 'Bead::Test::Corp'), "1.0", "$how: the pinned module";
        is $version->($app, 'Bead::Test::Public'), "1.0", "$how: the rest from CPAN, not the corp index's 9.0";

        # pinned to an index without it: CPAN has it, and isn't asked
        $app->write_cpanfile($how eq 'mirror =>'
            ? "mirror '$cpan';\nrequires 'Bead::Test::Pinned', mirror => '$corp/';\n"
            : "mirror '$cpan';\nrequires 'Bead::Test::Pinned';\n");
        $app->write_file('bead.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\nexplicit = true\n\n[sources]\n"Bead::Test::Pinned" = { index = "corp" }\n}) if $how eq '[sources]';
        $app->cmd($bead, "install");
        isnt $app->exit_code, 0, "$how: not on its index";
        like $app->stderr, qr/Bead::Test::Pinned isn't on the index \S+.*no other index is asked/, "$how: says so" or diag $app->stderr;
    }
};

subtest 'an index that cannot be read fails the run' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror 'http://127.0.0.1:1/';\nmirror '$cpan';\nrequires 'Bead::Test::Pinned';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "CPAN has it, but the index ahead of it might too";
    like $app->stderr, qr/the index http:\/\/127\.0\.0\.1:1 can't be read/ or diag $app->stderr;

    # an index that's up and lacks it: on to the next
    $app->write_cpanfile("mirror '$corp/';\nmirror '$cpan';\nrequires 'Bead::Test::Pinned';\n");
    $app->cmd_ok($bead, "install");
};

subtest 'bead.toml is checked' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Pinned';\n");
    my $fails = sub {
        my($toml, $re, $name) = @_;
        $app->write_file('bead.toml', $toml);
        $app->cmd($bead, "install");
        is $app->exit_code, 2, $name;
        like $app->stderr, $re, $name or diag $app->stderr;
    };
    $fails->(qq{[[index]]\nname = "a"\nurl = "$corp/"\n\n[[index]]\nname = "a"\nurl = "$proxy/"\n}, qr/bead\.toml:6: index entry a: the name is already the index on line 2/, "a name twice");
    $fails->(qq{[[index]]\nname = "a"\nurl = "$corp/"\ndefault = true\n\n[[index]]\nname = "b"\nurl = "$proxy/"\ndefault = true\n}, qr/bead\.toml:7: .*a on line 2 is the default index already/, "two defaults");
    $fails->(qq{[[index]]\nname = "a"\nurl = "$corp/"\n\n[sources]\n"Foo" = { index = "b" }\n}, qr/bead\.toml:\d+: sources: Foo names the index "b", which isn't an \[\[index\]\] here/, "a source naming no index");
    (my $login = "$corp/") =~ s{http://}{http://alice:s3cret\@};
    $fails->(qq{[[index]]\nname = "a"\nurl = "$login"\n}, qr/bead\.toml:3: .*\.netrc/, "a login in the url");
    unlike $app->stderr, qr/s3cret/, "not shown";
    $fails->("[install]\nmirror-only = true\n", qr/install\.mirror-only is gone: make the mirror the default index/, "mirror-only");
};

# what the review of the model found (PER-239)
my $sentinel_dir = Path::Tiny->tempdir;
my $sentinel = $sentinel_dir->child('ran');
{
    # a release whose Makefile.PL leaves a file behind: whether its code ran
    my $path = $corp_web->release('Bead-Test-Sentinel', '1.0');
    my $tar = Archive::Tar->new;
    $tar->add_data("Bead-Test-Sentinel-1.0/Makefile.PL", qq{open my \$f, ">>", "$sentinel"; close \$f;\nuse ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Sentinel", VERSION => "1.0");\n});
    $tar->add_data("Bead-Test-Sentinel-1.0/lib/Bead/Test/Sentinel.pm", qq{package Bead::Test::Sentinel;\nour \$VERSION = "1.0";\n1;\n});
    $tar->write("$corp_web->{dir}/cpan.metacpan.org/authors/id/$path", COMPRESS_GZIP) or die $tar->error;
}

subtest '--frozen refuses an archive without its hash before running it' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Bead::Test::Sentinel';\n");
    $app->cmd_ok($bead, "install", "--default-index", $cpan);
    ok -e $sentinel, "its Makefile.PL ran on the install";
    $sentinel->remove;
    $app->dir->child($_)->remove_tree({ safe => 0 }) for 'local', '.state';
    my $lock = $app->dir->child('cpanfile.snapshot.sha256');
    $lock->spew(join "", grep !/Bead-Test-Sentinel/, $lock->lines);
    $app->cmd($bead, "install", "--frozen", "--default-index", $cpan);
    isnt $app->exit_code, 0, "refused";
    like $app->stderr, qr/Bead-Test-Sentinel-1\.0\.tar\.gz has no hash in cpanfile\.snapshot\.sha256/ or diag $app->stderr;
    ok !-e $sentinel, "and its Makefile.PL never ran";
};

subtest "a build of another index's release doesn't stand in for an owned module" => sub {
    my $home = Path::Tiny->tempdir;
    # another project builds CPAN's Shared 1.4 into the shared artifact repository
    my $other = cli(clean => 1);
    $other->write_cpanfile("mirror '$cpan';\nrequires 'Bead::Test::Shared';\n");
    $other->cmd_ok("env", "BEAD_HOME=$home", $bead, "install");
    is $version->($other, 'Bead::Test::Shared'), "1.4";
    # here the corp index owns Shared, at 1.2
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nmirror '$cpan';\nrequires 'Bead::Test::Shared', '1.3';\n");
    $app->cmd("env", "BEAD_HOME=$home", $bead, "install");
    isnt $app->exit_code, 0, "the cached 1.4 isn't taken";
    like $app->stderr, qr/that index lists Bead::Test::Shared/ or diag $app->stderr;
};

subtest 'a pinned module the index lacks: nothing public is asked' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Pinned', '>= 1.0', mirror => '$corp/';\n");
    $net_seen->spew("");
    $app->cmd(@offline, $bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/Bead::Test::Pinned isn't on the index \Q$corp\E/ or diag $app->stderr;
    is_deeply $public->(), [], "no cpanmetadb or MetaCPAN" or diag @{$public->()};
};

subtest 'a developer release is asked of MetaCPAN only for what CPAN owns' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$corp/';\nrequires 'Bead::Test::Corp', dev => 1;\n");
    $net_seen->spew("");
    $app->cmd_ok(@offline, $bead, "install");
    is_deeply $public->(), [], "the corp index owns it: MetaCPAN isn't asked" or diag @{$public->()};
    is $version->($app, 'Bead::Test::Corp'), "1.0";
};

subtest 'a broken line on an index is an error, not absence' => sub {
    my $bad = Path::Tiny->tempdir;
    $bad->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: 2\n\n" . sprintf("%-40s %s  %s\n", 'Bead::Test::Public', '1.0', '../bad.tar.gz') . "Bead::Test::Pinned 1.0\n";
    gzip \$text => $bad->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
    my $app = cli(clean => 1);
    for my $m ('Bead::Test::Public', 'Bead::Test::Pinned') {
        $app->write_cpanfile("mirror 'file://$bad';\nmirror '$cpan';\nrequires '$m';\n");
        $app->cmd($bead, "install");
        isnt $app->exit_code, 0, "$m: CPAN's isn't taken";
        like $app->stderr, qr/line for \Q$m\E/ or diag $app->stderr;
    }
};

subtest 'list --outdated for modules pinned to their index: nothing public' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Corp', mirror => '$corp/';\n");
    $app->cmd_ok($bead, "install");
    $net_seen->spew("");
    $app->cmd(@offline, $bead, "list", "--outdated", "--dev");
    is $app->exit_code, 0 or diag $app->stderr;
    is_deeply $public->(), [], "no CPAN index, cpanmetadb or MetaCPAN" or diag @{$public->()};
};

subtest 'bead add restores both files when the indexes conflict' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Bead::Test::Corp', mirror => '$corp/';\n");
    $app->write_file('bead.toml', qq{[[index]]\nname = "other"\nurl = "$proxy/"\nexplicit = true\n\n[sources]\n"Bead::Test::Corp" = { index = "other" }\n});
    my %before = map { $_ => $app->dir->child($_)->slurp_raw } 'cpanfile', 'bead.toml';
    $app->cmd($bead, "add", "-i", "$archives/", "Bead::Test::Pinned");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/Bead::Test::Corp/ or diag $app->stderr;
    is $app->dir->child($_)->slurp_raw, $before{$_}, "$_ as it was" for 'cpanfile', 'bead.toml';
};

subtest 'a relative index directory is taken from where bead runs' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Bead::Test::Corp';\n");
    my $sub = $app->dir->child('sub');
    $sub->mkpath;
    system("cp", "-R", "$corp_web->{dir}/cpan.metacpan.org", "$sub/pan") == 0 or die;
    $app->cmd_in_dir('sub', $bead, "install", "-i", "pan");
    is $app->exit_code, 0, "-i pan from sub/" or diag $app->stderr;
};

subtest 'traces keep an index login out' => sub {
    (my $login = "$corp/") =~ s{http://}{http://alice:s3cret\@};
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Bead::Test::Corp';\n");
    $app->cmd("env", "BEAD_TRACE=1", $bead, "install", "-i", $login);
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->stderr, qr/s3cret/, "not in a trace line";
    like $app->stderr, qr/alice:\*\*\*\*\*\@/, "masked";
};

subtest 'bead tool install with an index of its own: the name stays private' => sub {
    my $app = cli(clean => 1);
    $net_seen->spew("");
    $app->cmd(@offline, "BEAD_HOME=" . $app->dir->child('home'), $bead, "tool", "install", "--default-index", "$corp/", "corptool");
    unlike $app->stderr, qr/there's no module corptool on CPAN/ or diag $app->stderr;
    is_deeply [grep /cpanmetadb/, @{$public->()}], [], "cpanmetadb isn't asked" or diag @{$public->()};
};

subtest "bead diff fetches an old release from the index it's pinned to" => sub {
    plan skip_all => "no git" unless `git --version` =~ /git/;
    my $app = cli(clean => 1);
    my @git = ("git", "-C", $app->dir->stringify, "-c", "user.name=t", "-c", "user.email=t\@t");
    $app->write_file('bead.toml', qq{[[index]]\nname = "corp"\nurl = "$corp/"\nexplicit = true\n\n[sources]\n"Bead::Test::Corp" = { index = "corp" }\n});
    $app->write_cpanfile("mirror '$cpan';\nrequires 'Bead::Test::Corp';\n");
    $app->cmd_ok($bead, "install");
    system(@git, "init", "-q") == 0 && system(@git, "add", "cpanfile", "cpanfile.snapshot") == 0 && system(@git, "commit", "-qm", "one") == 0 or die;
    $corp_web->release('Bead-Test-Corp', '2.0');
    $app->dir->child('.state/cache/sources')->remove_tree({ safe => 0 });
    $app->cmd_ok($bead, "update");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Corp-2\.0$/m;
    $app->dir->child('.state/cache/dists')->remove_tree({ safe => 0 });
    $asked->($corp_seen, 1);
    $app->cmd_ok($bead, "diff");
    like $app->stdout, qr/^Bead-Test-Corp 1\.0 -> 2\.0: no changelog$/m, "both archives read" or diag $app->stdout, $app->stderr;
    ok +(grep /Bead-Test-Corp-1\.0\.tar\.gz$/, @{$asked->($corp_seen)}), "the old one from the corp index";
};

done_testing;

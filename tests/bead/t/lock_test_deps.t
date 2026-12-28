# bead: with lock-test-deps = true in bead.toml (or BEAD_LOCK_TEST_DEPS=1), bead install and
# bead update pin what the dependencies' tests need in cpanfile.snapshot, as ordinary
# entries. They stay off @INC and out of local/, --frozen skips them, and turning the setting
# off drops them. The releases are a stand-in CPAN (Bead::Test::Web):
#   Bead-LT-App   requires Bead::LT::Dep; its tests require Bead::LT::TestOnly
#   Bead-LT-TestOnly  requires Bead::LT::TestDep; its own tests require Bead::LT::Deeper
#   Bead-LT-CycA  its tests require Bead::LT::CycB, which requires Bead::LT::CycA
#   Bead-LT-Feat  (a cpanfile feature) its tests require Bead::LT::FeatTest
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::Web;
use JSON::PP;

my $web = Bead::Test::Web->new;
$web->release('Bead-LT-Dep', '1.0');
$web->release('Bead-LT-App', '1.0', requires => { 'Bead::LT::Dep' => 0 }, test_requires => { 'Bead::LT::TestOnly' => 0, 'Test::More' => 0 });
$web->release('Bead-LT-TestDep', '1.0');
$web->release('Bead-LT-Deeper', '1.0');
$web->release('Bead-LT-TestOnly', '1.0', requires => { 'Bead::LT::TestDep' => 0 }, test_requires => { 'Bead::LT::Deeper' => 0 });
$web->release('Bead-LT-CycA', '1.0', test_requires => { 'Bead::LT::CycB' => 0 });
$web->release('Bead-LT-CycB', '1.0', requires => { 'Bead::LT::CycA' => 0 });
$web->release('Bead-LT-FeatTest', '1.0');
$web->release('Bead-LT-Feat', '1.0', test_requires => { 'Bead::LT::FeatTest' => 0 });
local $ENV{BEAD_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $cpanfile = "mirror '$mirror';\nrequires 'Bead::LT::App';\n";
my $on = "[install]\nlock-test-deps = true\n";
my $pins = sub { [ $_[0]->dir->child('cpanfile.snapshot')->slurp =~ /^  (Bead-LT-\S+)$/mg ] };
my $snap = sub { $_[0]->dir->child('cpanfile.snapshot')->slurp };

subtest 'install pins the test requirements, and keeps them off @INC and out of local/' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile);
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Bead-LT-App-1.0 Bead-LT-Dep-1.0)], "off: only what the project needs";

    $app->write_file('bead.toml', $on);
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Bead-LT-App-1.0 Bead-LT-Dep-1.0 Bead-LT-TestDep-1.0 Bead-LT-TestOnly-1.0)], "on: App's test requirement and what it needs; not the test module's own test requirements" or diag $app->stderr;
    like $app->stderr, qr/^ \+ Bead-LT-TestOnly /m, "the summary lists them";
    like $app->dir->child('cpanfile.snapshot.sha256')->slurp, qr/Bead-LT-TestOnly-1\.0\.tar\.gz$/m, "with their digests";
    unlike $snap->($app), qr/^  Bead-LT-App-1\.0\n(?:    .*\n)*?      Bead::LT::TestOnly/m, "the entry's requirements record no test edge";
    ok decode_json($app->dir->child('.bead/env.json')->slurp)->{lock_test_deps}, "env.json records the setting";

    $app->run_ok("exec", "perl", "-MBead::LT::Dep", "-e1");
    $app->run("exec", "perl", "-MBead::LT::TestOnly", "-e1");
    isnt $app->exit_code, 0, "bead exec doesn't see a dependency's test-only module";
    like $app->stderr, qr/Can't locate Bead\/LT\/TestOnly\.pm/;

    my $written = $snap->($app);
    $app->run_ok("install", "--local");
    ok -f $app->dir->child("local/lib/perl5/Bead/LT/Dep.pm"), "install --local copies the project's modules";
    ok !-e $app->dir->child("local/lib/perl5/Bead/LT/TestOnly.pm"), "and not the test-only ones";
    is $snap->($app), $written, "a second install writes the same snapshot";
    $app->run_ok("install", "--frozen");
    is $snap->($app), $written, "and --frozen leaves it";

    # bead list and bead tree show the project's dependencies
    $app->run_ok("list");
    unlike $app->stdout, qr/TestOnly/, "bead list leaves them out";
};

subtest 'a cold install and a warm one write the same snapshot' => sub {
    my $cold = cli(clean => 1);
    $cold->write_cpanfile($cpanfile);
    $cold->write_file('bead.toml', $on);
    $cold->run_ok("install");
    my $first = $snap->($cold);
    is_deeply $pins->($cold), [qw(Bead-LT-App-1.0 Bead-LT-Dep-1.0 Bead-LT-TestDep-1.0 Bead-LT-TestOnly-1.0)], "a cold install pins them in one run" or diag $cold->stderr;
    $cold->dir->child('cpanfile.snapshot')->remove;
    $cold->dir->child('cpanfile.snapshot.sha256')->remove;
    $cold->run_ok("install");
    is $snap->($cold), $first, "with every build there, the same bytes";
};

subtest '--frozen skips the test-only modules' => sub {
    my $made = cli(clean => 1);
    $made->write_cpanfile($cpanfile);
    $made->write_file('bead.toml', $on);
    $made->run_ok("install");

    my $ci = cli(clean => 1);
    $ci->write_cpanfile($cpanfile);
    $ci->write_file('bead.toml', $on);
    $ci->write_file($_, $made->dir->child($_)->slurp) for 'cpanfile.snapshot', 'cpanfile.snapshot.sha256';
    $ci->run_ok("install", "--frozen");
    my $home = $ci->dir->child(".state/bead-home");
    my @dists; $home->visit(sub { push @dists, $_[0]->basename if $_[0]->is_dir && $_[0]->basename =~ /^Bead-LT-/ }, { recurse => 1 });
    ok +(grep { $_ eq 'Bead-LT-Dep-1.0' } @dists), "the project's modules are built" or diag "@dists";
    ok !(grep { /TestOnly|TestDep/ } @dists), "the test-only ones aren't" or diag "@dists";
    is $snap->($ci), $snap->($made), "and the snapshot is as committed";
    $ci->run("exec", "perl", "-MBead::LT::App", "-e1");
    is $ci->exit_code, 0, "the project runs";
    is $ci->stderr, "", "and exec finds the install up to date";
};

subtest 'turning it off drops the test-only entries' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile);
    $app->write_file('bead.toml', $on);
    $app->run_ok("install");
    like $snap->($app), qr/^  Bead-LT-TestOnly-1\.0$/m;

    {
        local $ENV{BEAD_LOCK_TEST_DEPS} = 0;
        local $ENV{BEAD_TRACE} = 1;
        $app->run_ok("install");
        like $app->stderr, qr/^\[trace [^\]]*\] setting install\.lock-test-deps = false \(BEAD_LOCK_TEST_DEPS\)$/m, "BEAD_LOCK_TEST_DEPS=0 wins over bead.toml";
    }
    is_deeply $pins->($app), [qw(Bead-LT-App-1.0 Bead-LT-Dep-1.0)], "they're dropped" or diag $app->stderr;
    like $app->stderr, qr/^ - Bead-LT-TestOnly /m;
    unlike $app->dir->child('cpanfile.snapshot.sha256')->slurp, qr/TestOnly/;

    # the setting is part of what the install was made with
    $app->run("exec", "perl", "-e1");
    like $app->stderr, qr/^! lock-test-deps has been turned on since the last `bead install`/m, "exec says the install is out of date";
    $app->run_ok("run", "perl", "-e", "print qq{ran\\n}");
    like $app->stderr, qr/^bead run: lock-test-deps is on, and the last install didn't pin test requirements; installing the project first/m, "bead run installs first";
    is $app->stdout, "ran\n";
    is_deeply $pins->($app), [qw(Bead-LT-App-1.0 Bead-LT-Dep-1.0 Bead-LT-TestDep-1.0 Bead-LT-TestOnly-1.0)], "and pins them again";

    # off in bead.toml: gone again
    my $pinned = $snap->($app);
    $app->dir->child('bead.toml')->remove;
    $app->run_ok("run", "perl", "-e1");
    like $app->stderr, qr/^bead run: lock-test-deps is off since the last install; installing the project first/m;
    is_deeply $pins->($app), [qw(Bead-LT-App-1.0 Bead-LT-Dep-1.0)], "off: the test-only entries go" or diag $app->stderr;
    # and so does an entry an older bead test-deps left, which nothing reaches
    (my $legacy = $pinned) =~ s/Bead-LT-TestOnly/Bead-LT-Deeper/g;
    $legacy =~ s/Bead::LT::TestOnly/Bead::LT::Deeper/g;
    my ($entry) = $legacy =~ /^(  Bead-LT-Deeper-1\.0\n(?:    .*\n)+)/m or die "no entry";
    $app->dir->child('cpanfile.snapshot')->append($entry);
    $app->run_ok("install", "--frozen");
    like $snap->($app), qr/^  Bead-LT-Deeper-1\.0$/m, "--frozen leaves the snapshot as it is";
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Bead-LT-App-1.0 Bead-LT-Dep-1.0)], "a legacy test-only entry goes too" or diag $app->stderr;

    {
        local $ENV{BEAD_LOCK_TEST_DEPS} = 1;
        $app->run_ok("install");
        like $snap->($app), qr/^  Bead-LT-TestOnly-1\.0$/m, "BEAD_LOCK_TEST_DEPS=1 turns it on without bead.toml";
    }
};

subtest 'a test requirement that needs what it tests, and a feature not selected' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::LT::CycA';\nfeature 'extra', 'Extra' => sub { requires 'Bead::LT::Feat' };\n");
    $app->write_file('bead.toml', $on);
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Bead-LT-CycA-1.0 Bead-LT-CycB-1.0 Bead-LT-Feat-1.0 Bead-LT-FeatTest-1.0)], "CycB is pinned for CycA's tests; every feature's test requirements are pinned" or diag $app->stderr;
    $app->run("exec", "perl", "-MBead::LT::CycB", "-e1");
    isnt $app->exit_code, 0, "CycB is test-only, though it requires CycA";
    $app->run("exec", "perl", "-MBead::LT::Feat", "-e1");
    isnt $app->exit_code, 0, "the feature isn't selected";
};

subtest 'bead update updates them' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile);
    $app->write_file('bead.toml', $on);
    $app->run_ok("install");
    $web->release('Bead-LT-TestDep', '1.1');
    $web->release('Bead-LT-TestOnly', '1.1', requires => { 'Bead::LT::TestDep' => 0 }, test_requires => { 'Bead::LT::Deeper' => 0 });
    $app->run_ok("install");
    like $snap->($app), qr/^  Bead-LT-TestOnly-1\.0$/m, "an install keeps the pins";
    $app->run_ok("update", "Bead::LT::TestOnly");
    is_deeply $pins->($app), [qw(Bead-LT-App-1.0 Bead-LT-Dep-1.0 Bead-LT-TestDep-1.0 Bead-LT-TestOnly-1.1)], "bead update MODULE takes a test-only module's newest" or diag $app->stderr;
    $app->run_ok("update");
    is_deeply $pins->($app), [qw(Bead-LT-App-1.0 Bead-LT-Dep-1.0 Bead-LT-TestDep-1.1 Bead-LT-TestOnly-1.1)], "a full update takes them all, and pins no more than an install does" or diag $app->stderr;
    my $updated = $snap->($app);
    $app->run_ok("install");
    is $snap->($app), $updated, "the next install agrees";
};

subtest 'one version of a module: a test requirement raises a pin, or conflicts' => sub {
    $web->release('Bead-LT-Lib', '1.0');
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::LT::Lib';\n");
    $app->write_file('bead.toml', $on);
    $app->run_ok("install");
    $web->release('Bead-LT-Lib', '2.0');
    $web->release('Bead-LT-Wants2', '1.0', test_requires => { 'Bead::LT::Lib' => '2.0' });

    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::LT::Lib';\nrequires 'Bead::LT::Wants2';\n");
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Bead-LT-Lib-2.0 Bead-LT-Wants2-1.0)], "Wants2's tests need Lib 2.0: the project's Lib is raised" or diag $app->stderr;
    $app->run_ok("exec", "perl", "-MBead::LT::Lib", "-e", "print Bead::LT::Lib->VERSION");
    is $app->stdout, "2.0", "and that's the one on \@INC";

    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::LT::Lib', '< 2';\nrequires 'Bead::LT::Wants2';\n");
    my $before = $snap->($app);
    $app->run("install");
    isnt $app->exit_code, 0, "a test requirement the cpanfile rules out fails the install";
    like $app->stderr, qr/^error: no version of Bead::LT::Lib satisfies every requirement on it:\n/m or diag $app->stderr;
    like $app->stderr, qr/^  < 2\s+the cpanfile$/m;
    like $app->stderr, qr/^  >= 2\.0\s+required by Bead-LT-Wants2-1\.0 to test$/m, "it names whose tests ask";
    like $app->stderr, qr/^lock-test-deps = true pins what the dependencies' tests need/m, "and what makes that count";
    is $snap->($app), $before, "nothing is written";
    {
        local $ENV{BEAD_LOCK_TEST_DEPS} = 0;
        $app->run_ok("install");
        is_deeply $pins->($app), [qw(Bead-LT-Lib-1.0 Bead-LT-Wants2-1.0)], "off, it installs";
    }
};

subtest 'a test-only module that fails to build fails the install' => sub {
    $web->release('Bead-LT-Broken', '1.0', files => { 'Makefile.PL' => "die 'this dist does not build';\n" });
    $web->release('Bead-LT-NeedsBroken', '1.0', test_requires => { 'Bead::LT::Broken' => 0 });
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::LT::NeedsBroken';\n");
    $app->write_file('bead.toml', $on);
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^error: Bead-LT-Broken-1\.0 \(for Bead::LT::Broken\) failed to build$/m or diag $app->stderr;
    like $app->stderr, qr/^  Bead::LT::Broken is needed by the tests of Bead-LT-NeedsBroken-1\.0 \(lock-test-deps = true pins what the dependencies' tests need\)$/m, "it says whose tests need it";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "nothing is written";
};

# Without a snapshot, an install asks for the newest release of each dist the builds
# already there reach. That minimum stays within what the dependencies, and their tests,
# ask of the module: the same install with and without builds in the build cache.
subtest 'with builds already there, a first install resolves as one without' => sub {
    my $web = Bead::Test::Web->new;
    $web->release('Bead-WC-Lib', '1.0');
    $web->release('Bead-WC-Lib', '2.0');
    $web->release('Bead-WC-App', '1.0', requires => { 'Bead::WC::Lib' => '< 2' });
    $web->release('Bead-WC-TApp', '1.0', test_requires => { 'Bead::WC::Lib' => '< 2' });
    local $ENV{BEAD_TEST_WEB} = $web->dir;
    my $mirror = $web->mirror;
    for my $case (['App', '', "a dependency's upper bound"], ['TApp', $on, "a test requirement's, with lock-test-deps"]) {
        my($name, $toml, $what) = @$case;
        my $app = cli(clean => 1);
        $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::WC::$name';\n");
        $app->write_file('bead.toml', $toml) if $toml;
        $app->run_ok("install");
        my $cold = $snap->($app);
        like $cold, qr/^  Bead-WC-Lib-1\.0$/m, "$what: the release that fits";
        $app->dir->child($_)->remove for 'cpanfile.snapshot', 'cpanfile.snapshot.sha256';
        $app->run_ok("install");
        is $app->dir->child('cpanfile.snapshot')->slurp, $cold, "$what: the same snapshot from the builds" or diag $app->stderr;
        $app->run_ok("update");
        is $app->dir->child('cpanfile.snapshot')->slurp, $cold, "$what: and a full update keeps it" or diag $app->stderr;
    }
};

# A's tests need a newer release of a module than core has, which A runs with. The dist
# taken for the tests serves A too: what its own tests need is pinned by the same install.
subtest "a core module a test requirement takes from CPAN has its own test requirements pinned at once" => sub {
    my $web = Bead::Test::Web->new;
    $web->release('Bead-CP-T', '1.0');
    $web->release('Text-Wrap', '9999.01', test_requires => { 'Bead::CP::T' => 0 });
    $web->release('Bead-CP-A', '1.0', requires => { 'Text::Wrap' => 0 }, test_requires => { 'Text::Wrap' => '9999' });
    local $ENV{BEAD_TEST_WEB} = $web->dir;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Bead::CP::A';\n");
    $app->write_file('bead.toml', $on);
    $app->run_ok("install");
    my $first = $snap->($app);
    is_deeply [ $first =~ /^  (\S+)$/mg ], [qw(Bead-CP-A-1.0 Bead-CP-T-1.0 Text-Wrap-9999.01)], "the dist, and what its tests need" or diag $app->stderr;
    $app->run_ok("install");
    is $snap->($app), $first, "the next install changes nothing";
    like $app->stderr, qr/\AUp to date \(3 dists\)\n\z/, "and lists no change";
    $app->run_ok("test-deps", "--frozen");
};

done_testing;

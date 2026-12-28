# caravan: with lock-test-deps = true in caravan.toml (or CARAVAN_LOCK_TEST_DEPS=1), caravan install and
# caravan update pin what the dependencies' tests need in cpanfile.snapshot, as ordinary
# entries. They stay off @INC and out of local/, --frozen skips them, and turning the setting
# off drops them. The releases are a stand-in CPAN (Caravan::Test::Web):
#   Caravan-LT-App   requires Caravan::LT::Dep; its tests require Caravan::LT::TestOnly
#   Caravan-LT-TestOnly  requires Caravan::LT::TestDep; its own tests require Caravan::LT::Deeper
#   Caravan-LT-CycA  its tests require Caravan::LT::CycB, which requires Caravan::LT::CycA
#   Caravan-LT-Feat  (a cpanfile feature) its tests require Caravan::LT::FeatTest
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;
use JSON::PP;

my $web = Caravan::Test::Web->new;
$web->release('Caravan-LT-Dep', '1.0');
$web->release('Caravan-LT-App', '1.0', requires => { 'Caravan::LT::Dep' => 0 }, test_requires => { 'Caravan::LT::TestOnly' => 0, 'Test::More' => 0 });
$web->release('Caravan-LT-TestDep', '1.0');
$web->release('Caravan-LT-Deeper', '1.0');
$web->release('Caravan-LT-TestOnly', '1.0', requires => { 'Caravan::LT::TestDep' => 0 }, test_requires => { 'Caravan::LT::Deeper' => 0 });
$web->release('Caravan-LT-CycA', '1.0', test_requires => { 'Caravan::LT::CycB' => 0 });
$web->release('Caravan-LT-CycB', '1.0', requires => { 'Caravan::LT::CycA' => 0 });
$web->release('Caravan-LT-FeatTest', '1.0');
$web->release('Caravan-LT-Feat', '1.0', test_requires => { 'Caravan::LT::FeatTest' => 0 });
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $cpanfile = "mirror '$mirror';\nrequires 'Caravan::LT::App';\n";
my $on = "[install]\nlock-test-deps = true\n";
my $pins = sub { [ $_[0]->dir->child('cpanfile.snapshot')->slurp =~ /^  (Caravan-LT-\S+)$/mg ] };
my $snap = sub { $_[0]->dir->child('cpanfile.snapshot')->slurp };

subtest 'install pins the test requirements, and keeps them off @INC and out of local/' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile);
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Caravan-LT-App-1.0 Caravan-LT-Dep-1.0)], "off: only what the project needs";

    $app->write_file('caravan.toml', $on);
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Caravan-LT-App-1.0 Caravan-LT-Dep-1.0 Caravan-LT-TestDep-1.0 Caravan-LT-TestOnly-1.0)], "on: App's test requirement and what it needs; not the test module's own test requirements" or diag $app->stderr;
    like $app->stderr, qr/^ \+ Caravan-LT-TestOnly /m, "the summary lists them";
    like $app->dir->child('cpanfile.snapshot.sha256')->slurp, qr/Caravan-LT-TestOnly-1\.0\.tar\.gz$/m, "with their digests";
    unlike $snap->($app), qr/^  Caravan-LT-App-1\.0\n(?:    .*\n)*?      Caravan::LT::TestOnly/m, "the entry's requirements record no test edge";
    ok decode_json($app->dir->child('.caravan/env.json')->slurp)->{lock_test_deps}, "env.json records the setting";

    $app->run_ok("exec", "perl", "-MCaravan::LT::Dep", "-e1");
    $app->run("exec", "perl", "-MCaravan::LT::TestOnly", "-e1");
    isnt $app->exit_code, 0, "caravan exec doesn't see a dependency's test-only module";
    like $app->stderr, qr/Can't locate Caravan\/LT\/TestOnly\.pm/;

    my $written = $snap->($app);
    $app->run_ok("install", "--local");
    ok -f $app->dir->child("local/lib/perl5/Caravan/LT/Dep.pm"), "install --local copies the project's modules";
    ok !-e $app->dir->child("local/lib/perl5/Caravan/LT/TestOnly.pm"), "and not the test-only ones";
    is $snap->($app), $written, "a second install writes the same snapshot";
    $app->run_ok("install", "--frozen");
    is $snap->($app), $written, "and --frozen leaves it";

    # caravan list and caravan tree show the project's dependencies
    $app->run_ok("list");
    unlike $app->stdout, qr/TestOnly/, "caravan list leaves them out";
};

subtest 'a cold install and a warm one write the same snapshot' => sub {
    my $cold = cli(clean => 1);
    $cold->write_cpanfile($cpanfile);
    $cold->write_file('caravan.toml', $on);
    $cold->run_ok("install");
    my $first = $snap->($cold);
    is_deeply $pins->($cold), [qw(Caravan-LT-App-1.0 Caravan-LT-Dep-1.0 Caravan-LT-TestDep-1.0 Caravan-LT-TestOnly-1.0)], "a cold install pins them in one run" or diag $cold->stderr;
    $cold->dir->child('cpanfile.snapshot')->remove;
    $cold->dir->child('cpanfile.snapshot.sha256')->remove;
    $cold->run_ok("install");
    is $snap->($cold), $first, "with every build there, the same bytes";
};

subtest '--frozen skips the test-only modules' => sub {
    my $made = cli(clean => 1);
    $made->write_cpanfile($cpanfile);
    $made->write_file('caravan.toml', $on);
    $made->run_ok("install");

    my $ci = cli(clean => 1);
    $ci->write_cpanfile($cpanfile);
    $ci->write_file('caravan.toml', $on);
    $ci->write_file($_, $made->dir->child($_)->slurp) for 'cpanfile.snapshot', 'cpanfile.snapshot.sha256';
    $ci->run_ok("install", "--frozen");
    my $home = $ci->dir->child(".state/caravan-home");
    my @dists; $home->visit(sub { push @dists, $_[0]->basename if $_[0]->is_dir && $_[0]->basename =~ /^Caravan-LT-/ }, { recurse => 1 });
    ok +(grep { $_ eq 'Caravan-LT-Dep-1.0' } @dists), "the project's modules are built" or diag "@dists";
    ok !(grep { /TestOnly|TestDep/ } @dists), "the test-only ones aren't" or diag "@dists";
    is $snap->($ci), $snap->($made), "and the snapshot is as committed";
    $ci->run("exec", "perl", "-MCaravan::LT::App", "-e1");
    is $ci->exit_code, 0, "the project runs";
    is $ci->stderr, "", "and exec finds the install up to date";
};

subtest 'turning it off drops the test-only entries' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile);
    $app->write_file('caravan.toml', $on);
    $app->run_ok("install");
    like $snap->($app), qr/^  Caravan-LT-TestOnly-1\.0$/m;

    {
        local $ENV{CARAVAN_LOCK_TEST_DEPS} = 0;
        local $ENV{CARAVAN_TRACE} = 1;
        $app->run_ok("install");
        like $app->stderr, qr/^\[trace [^\]]*\] setting install\.lock-test-deps = false \(CARAVAN_LOCK_TEST_DEPS\)$/m, "CARAVAN_LOCK_TEST_DEPS=0 wins over caravan.toml";
    }
    is_deeply $pins->($app), [qw(Caravan-LT-App-1.0 Caravan-LT-Dep-1.0)], "they're dropped" or diag $app->stderr;
    like $app->stderr, qr/^ - Caravan-LT-TestOnly /m;
    unlike $app->dir->child('cpanfile.snapshot.sha256')->slurp, qr/TestOnly/;

    # the setting is part of what the install was made with
    $app->run("exec", "perl", "-e1");
    like $app->stderr, qr/^! lock-test-deps has been turned on since the last `caravan install`/m, "exec says the install is out of date";
    $app->run_ok("run", "perl", "-e", "print qq{ran\\n}");
    like $app->stderr, qr/^caravan run: lock-test-deps is on, and the last install didn't pin test requirements; installing the project first/m, "caravan run installs first";
    is $app->stdout, "ran\n";
    is_deeply $pins->($app), [qw(Caravan-LT-App-1.0 Caravan-LT-Dep-1.0 Caravan-LT-TestDep-1.0 Caravan-LT-TestOnly-1.0)], "and pins them again";

    # off in caravan.toml: gone again
    my $pinned = $snap->($app);
    $app->dir->child('caravan.toml')->remove;
    $app->run_ok("run", "perl", "-e1");
    like $app->stderr, qr/^caravan run: lock-test-deps is off since the last install; installing the project first/m;
    is_deeply $pins->($app), [qw(Caravan-LT-App-1.0 Caravan-LT-Dep-1.0)], "off: the test-only entries go" or diag $app->stderr;
    # and so does an entry an older caravan test-deps left, which nothing reaches
    (my $legacy = $pinned) =~ s/Caravan-LT-TestOnly/Caravan-LT-Deeper/g;
    $legacy =~ s/Caravan::LT::TestOnly/Caravan::LT::Deeper/g;
    my ($entry) = $legacy =~ /^(  Caravan-LT-Deeper-1\.0\n(?:    .*\n)+)/m or die "no entry";
    $app->dir->child('cpanfile.snapshot')->append($entry);
    $app->run_ok("install", "--frozen");
    like $snap->($app), qr/^  Caravan-LT-Deeper-1\.0$/m, "--frozen leaves the snapshot as it is";
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Caravan-LT-App-1.0 Caravan-LT-Dep-1.0)], "a legacy test-only entry goes too" or diag $app->stderr;

    {
        local $ENV{CARAVAN_LOCK_TEST_DEPS} = 1;
        $app->run_ok("install");
        like $snap->($app), qr/^  Caravan-LT-TestOnly-1\.0$/m, "CARAVAN_LOCK_TEST_DEPS=1 turns it on without caravan.toml";
    }
};

subtest 'a test requirement that needs what it tests, and a feature not selected' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::LT::CycA';\nfeature 'extra', 'Extra' => sub { requires 'Caravan::LT::Feat' };\n");
    $app->write_file('caravan.toml', $on);
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Caravan-LT-CycA-1.0 Caravan-LT-CycB-1.0 Caravan-LT-Feat-1.0 Caravan-LT-FeatTest-1.0)], "CycB is pinned for CycA's tests; every feature's test requirements are pinned" or diag $app->stderr;
    $app->run("exec", "perl", "-MCaravan::LT::CycB", "-e1");
    isnt $app->exit_code, 0, "CycB is test-only, though it requires CycA";
    $app->run("exec", "perl", "-MCaravan::LT::Feat", "-e1");
    isnt $app->exit_code, 0, "the feature isn't selected";
};

subtest 'caravan update updates them' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile);
    $app->write_file('caravan.toml', $on);
    $app->run_ok("install");
    $web->release('Caravan-LT-TestDep', '1.1');
    $web->release('Caravan-LT-TestOnly', '1.1', requires => { 'Caravan::LT::TestDep' => 0 }, test_requires => { 'Caravan::LT::Deeper' => 0 });
    $app->run_ok("install");
    like $snap->($app), qr/^  Caravan-LT-TestOnly-1\.0$/m, "an install keeps the pins";
    $app->run_ok("update", "Caravan::LT::TestOnly");
    is_deeply $pins->($app), [qw(Caravan-LT-App-1.0 Caravan-LT-Dep-1.0 Caravan-LT-TestDep-1.0 Caravan-LT-TestOnly-1.1)], "caravan update MODULE takes a test-only module's newest" or diag $app->stderr;
    $app->run_ok("update");
    is_deeply $pins->($app), [qw(Caravan-LT-App-1.0 Caravan-LT-Dep-1.0 Caravan-LT-TestDep-1.1 Caravan-LT-TestOnly-1.1)], "a full update takes them all, and pins no more than an install does" or diag $app->stderr;
    my $updated = $snap->($app);
    $app->run_ok("install");
    is $snap->($app), $updated, "the next install agrees";
};

subtest 'one version of a module: a test requirement raises a pin, or conflicts' => sub {
    $web->release('Caravan-LT-Lib', '1.0');
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::LT::Lib';\n");
    $app->write_file('caravan.toml', $on);
    $app->run_ok("install");
    $web->release('Caravan-LT-Lib', '2.0');
    $web->release('Caravan-LT-Wants2', '1.0', test_requires => { 'Caravan::LT::Lib' => '2.0' });

    $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::LT::Lib';\nrequires 'Caravan::LT::Wants2';\n");
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Caravan-LT-Lib-2.0 Caravan-LT-Wants2-1.0)], "Wants2's tests need Lib 2.0: the project's Lib is raised" or diag $app->stderr;
    $app->run_ok("exec", "perl", "-MCaravan::LT::Lib", "-e", "print Caravan::LT::Lib->VERSION");
    is $app->stdout, "2.0", "and that's the one on \@INC";

    $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::LT::Lib', '< 2';\nrequires 'Caravan::LT::Wants2';\n");
    my $before = $snap->($app);
    $app->run("install");
    isnt $app->exit_code, 0, "a test requirement the cpanfile rules out fails the install";
    like $app->stderr, qr/^error: no version of Caravan::LT::Lib satisfies every requirement on it:\n/m or diag $app->stderr;
    like $app->stderr, qr/^  < 2\s+the cpanfile$/m;
    like $app->stderr, qr/^  >= 2\.0\s+required by Caravan-LT-Wants2-1\.0 to test$/m, "it names whose tests ask";
    like $app->stderr, qr/^lock-test-deps = true pins what the dependencies' tests need/m, "and what makes that count";
    is $snap->($app), $before, "nothing is written";
    {
        local $ENV{CARAVAN_LOCK_TEST_DEPS} = 0;
        $app->run_ok("install");
        is_deeply $pins->($app), [qw(Caravan-LT-Lib-1.0 Caravan-LT-Wants2-1.0)], "off, it installs";
    }
};

subtest 'a test-only module that fails to build fails the install' => sub {
    $web->release('Caravan-LT-Broken', '1.0', files => { 'Makefile.PL' => "die 'this dist does not build';\n" });
    $web->release('Caravan-LT-NeedsBroken', '1.0', test_requires => { 'Caravan::LT::Broken' => 0 });
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::LT::NeedsBroken';\n");
    $app->write_file('caravan.toml', $on);
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^error: Caravan-LT-Broken-1\.0 \(for Caravan::LT::Broken\) failed to build$/m or diag $app->stderr;
    like $app->stderr, qr/^  Caravan::LT::Broken is needed by the tests of Caravan-LT-NeedsBroken-1\.0 \(lock-test-deps = true pins what the dependencies' tests need\)$/m, "it says whose tests need it";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "nothing is written";
};

# Without a snapshot, an install asks for the newest release of each dist the builds
# already there reach. That minimum stays within what the dependencies, and their tests,
# ask of the module: the same install with and without builds in the build cache.
subtest 'with builds already there, a first install resolves as one without' => sub {
    my $web = Caravan::Test::Web->new;
    $web->release('Caravan-WC-Lib', '1.0');
    $web->release('Caravan-WC-Lib', '2.0');
    $web->release('Caravan-WC-App', '1.0', requires => { 'Caravan::WC::Lib' => '< 2' });
    $web->release('Caravan-WC-TApp', '1.0', test_requires => { 'Caravan::WC::Lib' => '< 2' });
    local $ENV{CARAVAN_TEST_WEB} = $web->dir;
    my $mirror = $web->mirror;
    for my $case (['App', '', "a dependency's upper bound"], ['TApp', $on, "a test requirement's, with lock-test-deps"]) {
        my($name, $toml, $what) = @$case;
        my $app = cli(clean => 1);
        $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::WC::$name';\n");
        $app->write_file('caravan.toml', $toml) if $toml;
        $app->run_ok("install");
        my $cold = $snap->($app);
        like $cold, qr/^  Caravan-WC-Lib-1\.0$/m, "$what: the release that fits";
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
    my $web = Caravan::Test::Web->new;
    $web->release('Caravan-CP-T', '1.0');
    $web->release('Text-Wrap', '9999.01', test_requires => { 'Caravan::CP::T' => 0 });
    $web->release('Caravan-CP-A', '1.0', requires => { 'Text::Wrap' => 0 }, test_requires => { 'Text::Wrap' => '9999' });
    local $ENV{CARAVAN_TEST_WEB} = $web->dir;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Caravan::CP::A';\n");
    $app->write_file('caravan.toml', $on);
    $app->run_ok("install");
    my $first = $snap->($app);
    is_deeply [ $first =~ /^  (\S+)$/mg ], [qw(Caravan-CP-A-1.0 Caravan-CP-T-1.0 Text-Wrap-9999.01)], "the dist, and what its tests need" or diag $app->stderr;
    $app->run_ok("install");
    is $snap->($app), $first, "the next install changes nothing";
    like $app->stderr, qr/\AUp to date \(3 dists\)\n\z/, "and lists no change";
    $app->run_ok("test-deps", "--frozen");
};

done_testing;

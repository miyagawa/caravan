# caravan: with lock-test-deps, caravan test-deps runs the dependencies' suites with the set
# cpanfile.snapshot pins. It installs first when the project is out of date, and pins what's
# missing; --frozen is the strict form, for CI: it builds what's pinned and fails on a test
# requirement that isn't. The releases are a stand-in CPAN (Caravan::Test::Web):
#   Caravan-TL-App   its tests use Caravan::TL::TestOnly, which uses Caravan::TL::TestDep
#   Caravan-TL-Feat  (a cpanfile feature) has a suite too
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

my $web = Caravan::Test::Web->new;
my $t = sub { my $use = join "", map "use $_;\n", @_; { 't/use.t' => "use Test::More tests => 1;\n${use}ok 1;\n" } };
$web->release('Caravan-TL-TestDep', '1.0');
$web->release('Caravan-TL-TestOnly', '1.0', requires => { 'Caravan::TL::TestDep' => 0 },
    files => { 'lib/Caravan/TL/TestOnly.pm' => "package Caravan::TL::TestOnly;\nuse Caravan::TL::TestDep;\nour \$VERSION = '1.0';\n1;\n" });
$web->release('Caravan-TL-App', '1.0', test_requires => { 'Caravan::TL::TestOnly' => 0 }, files => $t->('Caravan::TL::App', 'Caravan::TL::TestOnly'));
$web->release('Caravan-TL-Feat', '1.0', files => $t->('Caravan::TL::Feat'));
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $cpanfile = "mirror '$mirror';\nrequires 'Caravan::TL::App';\nfeature 'extra', 'Extra' => sub { requires 'Caravan::TL::Feat' };\n";
my $on = "[install]\nlock-test-deps = true\n";
my $pins = sub { [ $_[0]->dir->child('cpanfile.snapshot')->slurp =~ /^  (Caravan-TL-\S+)$/mg ] };
my @all = qw(Caravan-TL-App-1.0 Caravan-TL-Feat-1.0 Caravan-TL-TestDep-1.0 Caravan-TL-TestOnly-1.0);

my $app = cli(clean => 1);
my $snapfile = $app->dir->child('cpanfile.snapshot');
$app->write_cpanfile($cpanfile);

subtest 'off: --frozen is refused' => sub {
    $app->run_ok("install");
    $app->run("test-deps", "--frozen");
    is $app->exit_code, 2;
    is $app->stderr, "error: caravan test-deps --frozen needs lock-test-deps = true in caravan.toml: test requirements aren't pinned otherwise\n";
};

subtest 'on: it installs first when the project is out of date, then runs with the locked set' => sub {
    $app->write_file('caravan.toml', $on);
    $app->run_ok("test-deps");
    like $app->stderr, qr/^caravan test-deps: lock-test-deps is on, and the last install didn't pin test requirements; installing the project first/m, "it says why it installs" or diag $app->stderr;
    is_deeply $pins->($app), \@all, "and the install pins the test requirements";
    like $app->stdout, qr/^Testing Caravan-TL-App-1\.0 \.\.\. OK/m, "App's suite runs, with its test requirement on \@INC" or diag $app->stdout, $app->stderr;
    unlike $app->stdout, qr/Caravan-TL-Feat/, "a feature that isn't selected isn't tested";
    like $app->stdout, qr/^All 1 passed$/m;
    unlike $app->stdout, qr/resolved for this run only/;

    my $written = $snapfile->slurp;
    $app->run_ok("test-deps");
    is $app->stderr, "", "up to date: nothing is installed";
    is $snapfile->slurp, $written, "and nothing is written";
    $app->run_ok("test-deps", "--frozen");
    like $app->stdout, qr/^All 1 passed$/m, "--frozen runs the same";
    is $snapfile->slurp, $written;

    $app->run_ok("install", "--feature", "extra");
    $app->run_ok("test-deps");
    like $app->stdout, qr/^Testing Caravan-TL-Feat-1\.0 \.\.\. OK/m, "a selected feature's suite runs";
    like $app->stdout, qr/^All 2 passed$/m;
    $app->run_ok("install");
};

subtest 'a test requirement the snapshot lacks: --frozen fails, a plain run pins it' => sub {
    my $written = $snapfile->slurp;
    (my $without = $written) =~ s/^  Caravan-TL-Test(?:Only|Dep)-1\.0\n(?:    .*\n)+//mg;
    $snapfile->spew($without);
    # its checksums go with it
    my $shafile = $app->dir->child('cpanfile.snapshot.sha256');
    my $sums = $shafile->slurp_raw;
    $shafile->spew_raw(join "", grep !/Caravan-TL-Test/, split /^/, $sums);
    is_deeply $pins->($app), [qw(Caravan-TL-App-1.0 Caravan-TL-Feat-1.0)], "as another OS, or Carton, would have left it";

    $app->run("test-deps", "--frozen");
    isnt $app->exit_code, 0, "--frozen fails";
    like $app->stderr, qr/^error: Caravan::TL::TestOnly \(required by Caravan-TL-App-1\.0's tests\) isn't in cpanfile\.snapshot, so caravan test-deps --frozen can't run the suite\. If the snapshot was written on another OS or perl, a dist can need other modules here: run `caravan install` once on this one, and commit what it adds$/m, "naming the module and whose tests need it" or diag $app->stderr;
    is $snapfile->slurp, $without, "and writes nothing";

    # the frozen install made the project current: this run finds the pin missing itself
    $app->run_ok("test-deps");
    is_deeply $pins->($app), \@all, "a plain run pins it again, as caravan install would" or diag $app->stderr;
    like $app->stdout, qr/^Testing Caravan-TL-App-1\.0 \.\.\. OK/m;
    is $snapfile->slurp, $written, "the same snapshot";
};

subtest 'a usage error installs nothing' => sub {
    my $stale = cli(clean => 1);
    $stale->write_cpanfile($cpanfile);
    $stale->write_file('caravan.toml', $on);
    for my $bad (["--timeout", "soon"], ["--frozne"], ["-j", "many"]) {
        $stale->run("test-deps", @$bad);
        is $stale->exit_code, 2, "@$bad is a usage error";
        unlike $stale->stderr, qr/installing the project first/, "and the project isn't installed for it";
        ok !-e $stale->dir->child('cpanfile.snapshot'), "no snapshot is written";
    }
};

subtest 'CI: install --frozen, then test-deps --frozen builds the test-only modules' => sub {
    my $ci = cli(clean => 1);
    $ci->write_cpanfile($cpanfile);
    $ci->write_file('caravan.toml', $on);
    $ci->write_file($_, $app->dir->child($_)->slurp) for 'cpanfile.snapshot', 'cpanfile.snapshot.sha256';
    my $committed = $snapfile->slurp;
    $ci->run_ok("install", "--frozen");
    $ci->run_ok("test-deps", "--frozen");
    like $ci->stdout, qr/^Testing Caravan-TL-App-1\.0 \.\.\. OK/m or diag $ci->stdout, $ci->stderr;
    is $ci->dir->child('cpanfile.snapshot')->slurp, $committed, "the snapshot is as committed";

    # without an install: test-deps --frozen installs the snapshot first, and writes nothing
    my $fresh = cli(clean => 1);
    $fresh->write_cpanfile($cpanfile);
    $fresh->write_file('caravan.toml', $on);
    $fresh->write_file($_, $app->dir->child($_)->slurp) for 'cpanfile.snapshot', 'cpanfile.snapshot.sha256';
    $fresh->run_ok("test-deps", "--frozen");
    like $fresh->stderr, qr/^caravan test-deps: the project isn't installed yet; installing the project first, with cpanfile\.snapshot's versions/m;
    like $fresh->stdout, qr/^All 1 passed$/m or diag $fresh->stdout, $fresh->stderr;
    is $fresh->dir->child('cpanfile.snapshot')->slurp, $committed;

    # no .sha256: the install it starts with and the check of the test-only builds say so once
    my $bare = cli(clean => 1);
    # one index: with more, --frozen needs the .sha256
    (my $no_mirror = $cpanfile) =~ s/^mirror .*\n//;
    $bare->write_cpanfile($no_mirror);
    $bare->write_file('caravan.toml', qq{$on\n[[index]]\nname = "pan"\nurl = "$mirror"\ndefault = true\n});
    $bare->write_file('cpanfile.snapshot', $committed);
    $bare->run_ok("test-deps", "--frozen");
    my @said = $bare->stderr =~ /^! There's no cpanfile\.snapshot\.sha256/mg;
    is scalar @said, 1, "the missing .sha256 is said once" or diag $bare->stderr;
    like $bare->stdout, qr/^All 1 passed$/m;
};

subtest '--frozen checks the lock for the test-only builds too' => sub {
    # a build that's reused, so nothing is fetched and checked on the way in: the archive
    # it was made from isn't the one the lock names
    my $shafile = $app->dir->child('cpanfile.snapshot.sha256');
    my $sums = $shafile->slurp_raw;
    $sums =~ s/^[0-9a-f]{8}(?=[0-9a-f]{56}  \S*Caravan-TL-TestDep-)/00000000/m or die "no checksum line for Caravan-TL-TestDep:\n$sums";
    $shafile->spew_raw($sums);
    $app->run_ok("install", "--frozen");
    $app->run("test-deps", "--frozen");
    isnt $app->exit_code, 0, "a build whose archive doesn't match the lock fails the run" or diag $app->stdout;
    like $app->stderr, qr/Caravan-TL-TestDep/, "naming it" or diag $app->stderr; diag $app->stderr;
    unlike $app->stdout, qr/^Testing /m, "before any suite runs";
};

done_testing;

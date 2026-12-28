# caravan: without lock-test-deps, caravan test-deps resolves the test suites' requirements for
# the run only, against the project's versions, and leaves cpanfile.snapshot alone; a test
# pin an older caravan wrote goes with the next install. Cookie::Baker's tests require Test::Time.
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli();
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };
my $sums = sub { $app->dir->child('cpanfile.snapshot.sha256')->slurp };

$app->write_cpanfile("requires 'Cookie::Baker';\n");
$app->run_ok("install");
unlike $snap->(), qr/Test-Time/, "an install doesn't resolve test requirements";
my ($before, $sums_before) = ($snap->(), $sums->());

$app->run_ok("test-deps", "Cookie::Baker");
like $app->stdout, qr/^Testing Cookie-Baker-[\d.]+ \.\.\. OK/m, "its suite runs, with Test::Time" or diag $app->stdout, $app->stderr;
like $app->stdout, qr/^All 1 passed$/m;
like $app->stdout, qr/^Test requirements resolved for this run only; lock-test-deps = true in caravan\.toml pins them$/m, "it says the snapshot doesn't pin them";
is $snap->(), $before, "cpanfile.snapshot is as it was";
is $sums->(), $sums_before, "and its .sha256";

$app->run_ok("test-deps", "Cookie::Baker");
is $snap->(), $before, "a second run too";

# the output level, before or after the command: the suites still run
$app->run_ok("test-deps", "-v", "Cookie::Baker");
like $app->stdout, qr/^Testing Cookie-Baker-[\d.]+ \.\.\. OK/m, "caravan test-deps -v runs the suite" or diag $app->stdout, $app->stderr;
$app->run_ok("-q", "test-deps", "Cookie::Baker");
is $app->stdout, "", "caravan -q test-deps runs it too, printing only failures" or diag $app->stderr;
$app->run("test-deps", "-j", "bad");
is $app->exit_code, 2, "a bad -j is a usage error";
like $app->stderr, qr/^error: invalid value 'bad' for '--jobs <JOBS>'/;

# a test-only pin from an older caravan test-deps: the next install drops it
{
    my $other = cli();
    $other->write_cpanfile("requires 'Test::Time';\n");
    $other->run_ok("install");
    my ($entry) = $other->dir->child('cpanfile.snapshot')->slurp =~ /^(  Test-Time-\S+\n(?:    .*\n)+)/m or die "no Test-Time entry";
    my $legacy = $before;
    $legacy =~ s/\z/$entry/;
    $app->dir->child('cpanfile.snapshot')->spew($legacy);
    like $snap->(), qr/^  Test-Time-/m;
    $app->run_ok("test-deps", "Cookie::Baker");
    is $snap->(), $legacy, "test-deps leaves it";
    $app->run_ok("install", "--frozen");
    is $snap->(), $legacy, "and so does install --frozen";
    $app->run_ok("install");
    like $app->stderr, qr/^ - Test-Time /m, "caravan install says it goes" or diag $app->stderr;
    is $snap->(), $before, "and drops it";
    unlike $sums->(), qr/Test-Time/;
}

$app->run("test-deps", "No::Such");
isnt $app->exit_code, 0;
like $app->stderr, qr/no test suite for No::Such in the project's dependencies/;

# a test requirement that needs another release of a module the project pins: an error
# that names both, and nothing is changed
{
    my $src = File::Temp::tempdir(CLEANUP => 1);
    my $dir = "$src/Caravan-TestNeedsNewer-0.01";
    mkdir $dir; mkdir "$dir/lib"; mkdir "$dir/lib/Caravan"; mkdir "$dir/t";
    open my $pm, ">", "$dir/lib/Caravan/TestNeedsNewer.pm" or die; print $pm "package Caravan::TestNeedsNewer; our \$VERSION = '0.01'; 1;\n"; close $pm;
    open my $t, ">", "$dir/t/ok.t" or die; print $t "use Test::More tests => 1; ok 1;\n"; close $t;
    # META_MERGE, not TEST_REQUIRES: the MakeMaker in perl 5.24 (7.10) files
    # TEST_REQUIRES under build in MYMETA, and the install would need Try::Tiny 99
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan::TestNeedsNewer', VERSION => '0.01', META_MERGE => { 'meta-spec' => { version => 2 }, prereqs => { test => { requires => { 'Try::Tiny' => '99' } } } });\n";
    close $mf;
    system("tar", "czf", "$dir.tar.gz", "-C", $src, "Caravan-TestNeedsNewer-0.01") == 0 or die;

    my $c = cli();
    $c->write_cpanfile("requires 'Try::Tiny';\nrequires 'Caravan::TestNeedsNewer', url => 'file://$dir.tar.gz';\n");
    $c->run_ok("install");
    my $was = $c->dir->child('cpanfile.snapshot')->slurp;
    $c->run("test-deps");
    isnt $c->exit_code, 0, "a conflict with a pin fails";
    like $c->stderr, qr/^error: no version of Try::Tiny satisfies every requirement on it:\n/m or diag $c->stderr;
    like $c->stderr, qr/^  >= 99\s+the tests of Caravan-TestNeedsNewer-0\.01$/m, "whose tests ask";
    like $c->stderr, qr/^  == [\d.]+\s+the project's cpanfile\.snapshot \(Try-Tiny-[\d.]+\)$/m, "and the pin";
    like $c->stderr, qr/`caravan update Try::Tiny` takes a newer release/, "what to do";
    is $c->dir->child('cpanfile.snapshot')->slurp, $was, "the snapshot is as it was";
}

# Two suites whose test requirements on a module can't both hold don't run with one @INC:
# neither is silently run with the other's release
subtest "test requirements that conflict are an error naming both" => sub {
    require Caravan::Test::Web;
    my $web = Caravan::Test::Web->new;
    $web->release('Caravan-TU-Lib', '1.0');
    $web->release('Caravan-TU-Lib', '2.0');
    my $t = { 't/ok.t' => "use Test::More tests => 1;\nok 1;\n" };
    $web->release('Caravan-TU-Old', '1.0', test_requires => { 'Caravan::TU::Lib' => '< 2' }, files => $t);
    $web->release('Caravan-TU-New', '1.0', test_requires => { 'Caravan::TU::Lib' => '2.0' }, files => $t);
    local $ENV{CARAVAN_TEST_WEB} = $web->dir;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Caravan::TU::Old';\nrequires 'Caravan::TU::New';\n");
    $app->run_ok("install");
    $app->run("test-deps");
    isnt $app->exit_code, 0;
    is $app->stderr, "error: The dependencies' tests don't agree on Caravan::TU::Lib:\n  >= 2.0    required by Caravan-TU-New-1.0's tests\n  < 2       required by Caravan-TU-Old-1.0's tests\nName the distributions to test (caravan test-deps Foo) to run them apart\n";
    unlike $app->stdout, qr/^Testing /m, "no suite runs";
    $app->run_ok("test-deps", "Caravan::TU::Old");
    like $app->stdout, qr/^Testing Caravan-TU-Old-1\.0 \.\.\. OK/m, "named, each runs with a release that fits" or diag $app->stdout, $app->stderr;
    $app->run_ok("test-deps", "Caravan::TU::New");
    like $app->stdout, qr/^Testing Caravan-TU-New-1\.0 \.\.\. OK/m or diag $app->stdout, $app->stderr;
};

done_testing;

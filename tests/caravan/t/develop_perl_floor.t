# caravan: `on develop => sub { requires 'perl', V }` gives the develop requirements a perl
# floor of their own. A release only develop needs is checked against it, and the modules
# core in every perl from it up count as core for those; what runtime and test need stays
# under the top-level requires 'perl'. On a perl below the develop floor the install leaves
# develop out, and the snapshot there is only read. The releases are a stand-in CPAN
# (Caravan::Test::Web); the one that needs perl 5.999 stands for a floor above this perl.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

my $web = Caravan::Test::Web->new;
# an author tool that needs a newer perl than the dist's own 5.008001
$web->release('Caravan-Test-DevTool', '1.0', perl => '5.010');
# one that needs a core module's version no perl before 5.014 has, which isn't on CPAN
$web->release('Caravan-Test-DevCore', '1.0', requires => { warnings => '1.12' });
$web->release('Caravan-Test-DevPlain', '1.0');
$web->release('Caravan-Test-DevAdded', '1.0');
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $cpanfile = sub {
    my(%o) = @_;
    my $floor = $o{floor} ? "    requires 'perl', '$o{floor}';\n" : "";
    join "", "mirror '$mirror';\nrequires 'perl', '5.008001';\n", map("requires '$_';\n", @{ $o{runtime} || [] }),
        "on develop => sub {\n$floor", map("    requires '$_';\n", @{ $o{develop} || [] }), "};\n";
};
my $snapshot_has = sub { my($app, $dist) = @_; $app->dir->child('cpanfile.snapshot')->slurp =~ /^  \Q$dist\E$/m };

subtest "a develop floor lets develop take a release that needs a newer perl than requires 'perl'" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->(floor => '5.010', runtime => ['Caravan::Test::DevPlain'], develop => ['Caravan::Test::DevTool']));
    $app->run("install");
    is $app->exit_code, 0, "installs" or diag $app->stderr;
    ok $snapshot_has->($app, 'Caravan-Test-DevTool-1.0'), "and pins the develop tool";
    $app->run("add", "Caravan::Test::DevAdded");
    is $app->exit_code, 0, "caravan add installs what it adds" or diag $app->stderr;
    ok $snapshot_has->($app, 'Caravan-Test-DevAdded-1.0'), "and pins it";
    $app->run("exec", "perl", "-MCaravan::Test::DevTool", "-e", 'print $Caravan::Test::DevTool::VERSION');
    is $app->stdout, "1.0", "exec loads it" or diag $app->stderr;
};

subtest "without one, the error gives the line" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->(develop => ['Caravan::Test::DevTool']));
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, qr/^error: the cpanfile's requires 'perl' allows perl 5\.008001, and$/m or diag $app->stderr;
    like $app->stderr, qr/^If only the develop requirements need these releases, set a separate minimum perl version for them:\n  on develop => sub \{ requires 'perl', '5\.010' \};$/m, "and the develop floor to add" or diag $app->stderr;
};

subtest "a release runtime needs too stays under requires 'perl'" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->(floor => '5.010', runtime => ['Caravan::Test::DevTool'], develop => ['Caravan::Test::DevTool', 'Caravan::Test::DevPlain']));
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, qr/^! Caravan-Test-DevTool-1\.0 needs perl 5\.010, and the cpanfile's requires 'perl' allows 5\.008001$/m, "before it's configured" or diag $app->stderr;
    unlike $app->stderr, qr/on develop => sub/, "no develop floor to add";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

subtest "a release only develop needs, above the develop floor" => sub {
    $web->release('Caravan-Test-DevNewer', '1.0', perl => '5.020');
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->(floor => '5.010', develop => ['Caravan::Test::DevNewer']));
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, qr/^! Caravan-Test-DevNewer-1\.0 needs perl 5\.020, and the cpanfile's on develop requires 'perl' allows 5\.010$/m or diag $app->stderr;
    like $app->stderr, qr/^error: the cpanfile's on develop requires 'perl' allows perl 5\.010, and$/m, "the develop floor's error";
    like $app->stderr, qr/or raise the on develop requires 'perl'\.$/m;
};

subtest "core by the develop floor's perls, for what only develop needs" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->(floor => '5.014', develop => ['Caravan::Test::DevCore']));
    $app->run("install");
    is $app->exit_code, 0, "warnings 1.12 is core from 5.014 up" or diag $app->stderr;
    ok $snapshot_has->($app, 'Caravan-Test-DevCore-1.0'), "pinned";
    $app->run("list");
    is $app->exit_code, 0, "caravan list walks it with the same core" or diag $app->stderr;
    like $app->stdout, qr/Caravan::Test::DevCore/, "and lists it";
    $app->run("tree");
    is $app->exit_code, 0, "so does caravan tree" or diag $app->stderr;

    my $strict = cli(clean => 1);
    $strict->write_cpanfile($cpanfile->(floor => '5.014', runtime => ['Caravan::Test::DevCore']));
    $strict->run("install");
    isnt $strict->exit_code, 0, "not for runtime, under 5.008001" or diag $strict->stderr;
};

subtest "a develop floor no higher than requires 'perl' changes nothing" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->(floor => '5.008001', develop => ['Caravan::Test::DevTool']));
    $app->run("install");
    isnt $app->exit_code, 0, "the tool is checked against 5.008001";
    like $app->stderr, qr/^error: the cpanfile's requires 'perl' allows perl 5\.008001, and$/m or diag $app->stderr;
};

subtest "below the develop floor: develop is left out, the snapshot is only read" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->(floor => '5.010', runtime => ['Caravan::Test::DevPlain'], develop => ['Caravan::Test::DevTool']));
    $app->run_ok("install");
    my $snapshot = $app->dir->child('cpanfile.snapshot');
    my $locked = $snapshot->slurp;
    my $sums = $app->dir->child('cpanfile.snapshot.sha256');
    my $locked_sums = $sums->exists ? $sums->slurp : undef;

    # as on a perl older than the tools need
    $app->write_cpanfile($cpanfile->(floor => '5.999', runtime => ['Caravan::Test::DevPlain'], develop => ['Caravan::Test::DevTool']));
    $app->run("install");
    is $app->exit_code, 0, "installs" or diag $app->stderr;
    like $app->stderr, qr/^Skipping the develop requirements: they need perl 5\.999\.0 or newer, and you're running perl [\d.]+$/m, "says so" or diag $app->stderr;
    is $snapshot->slurp, $locked, "the snapshot keeps the develop pins";
    is $sums->exists ? $sums->slurp : undef, $locked_sums, "and their checksums";
    $app->run("exec", "perl", "-MCaravan::Test::DevPlain", "-e", 'print eval { require Caravan::Test::DevTool; 1 } ? "tool" : "no tool"');
    is $app->stdout, "no tool", "runtime is there, the tool isn't" or diag $app->stderr;

    $app->run("install", "--frozen");
    is $app->exit_code, 0, "--frozen too" or diag $app->stderr;

    $app->run("add", "Caravan::Test::DevPlain");
    isnt $app->exit_code, 0, "add refuses";
    like $app->stderr, qr/^error: caravan add updates cpanfile\.snapshot, and the develop requirements need perl 5\.999\.0 or newer, and you're running perl [\d.]+\. Run caravan add with perl 5\.999\.0 or newer$/m or diag $app->stderr;
    $app->run("update");
    isnt $app->exit_code, 0, "so does update";

    $app->run("install", "--local", "--with-develop");
    isnt $app->exit_code, 0, "--with-develop refuses";
    like $app->stderr, qr/^error: --with-develop: the develop requirements need perl 5\.999\.0 or newer/m or diag $app->stderr;

    # a runtime requirement the snapshot doesn't pin: it would have to change
    $web->release('Caravan-Test-DevNew', '1.0');
    $app->write_cpanfile($cpanfile->(floor => '5.999', runtime => ['Caravan::Test::DevPlain', 'Caravan::Test::DevNew'], develop => ['Caravan::Test::DevTool']));
    $app->run("install");
    isnt $app->exit_code, 0, "a snapshot that would change: fails";
    like $app->stderr, qr/^Caravan doesn't update cpanfile\.snapshot here: the develop requirements need perl 5\.999\.0 or newer/m, "and says why" or diag $app->stderr;
    is $snapshot->slurp, $locked, "the snapshot is as it was";
};

subtest "below the develop floor, with no snapshot: installs the rest" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->(floor => '5.999', runtime => ['Caravan::Test::DevPlain'], develop => ['Caravan::Test::DevTool']));
    $app->run("install");
    is $app->exit_code, 0, "installs" or diag $app->stderr;
    ok $snapshot_has->($app, 'Caravan-Test-DevPlain-1.0'), "pins runtime";
    ok !$snapshot_has->($app, 'Caravan-Test-DevTool-1.0'), "and not the tool";
};

done_testing;

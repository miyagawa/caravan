# bead: `bead lib install --dev` takes developer (TRIAL) releases where one is newer, for
# the targets and their dependencies; without it a module only a developer release has
# isn't found. From cpm's 20_dev.t and cpanminus's dev_release.t and use_unsafe_inc.t.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';

my $app = cli(clean => 1);
my $version = sub {
    my($lib, $module) = @_;
    $app->run("lib", "list", "-l", $lib);
    $app->stdout =~ /^\Q$module\E \((\S+)\)$/m ? $1 : undef;
};
my @two = ("CPAN::Test::Dummy::Perl5::DevRelease", "CPAN::Test::Dummy::Perl5::DevRelease2");

$app->run_ok("lib", "install", "-L", "stable", @two);
is $version->("stable", $_), "0.001", "$_: the stable release" for @two;

$app->run_ok("lib", "install", "-L", "dev", "--dev", @two);
is $version->("dev", $_), "0.002", "$_ --dev: the newer developer release" for @two;

# a module only a developer release has
my $only = "CPAN::Test::Dummy::Perl5::Developer";
$app->run_fails("lib", "install", "-L", "only", $only);
like $app->stderr, qr/Couldn't find module or a distribution \Q$only\E/, "isn't found without --dev";
ok !$app->dir->child("only/lib/perl5/CPAN/Test/Dummy/Perl5/Developer.pm")->exists, "and isn't installed";
$app->run_ok("lib", "install", "-L", "only", "--dev", $only);
is $version->("only", $only), "0.01_01", "--dev finds it";

# developer releases with x_use_unsafe_inc, tests run: the test harness gets "." on @INC
# only when the dist asks for it, and both test suites pass
for my $case (["Fail", 0, qr/Do not load me/], ["One", 1, qr/Can't locate t.Foo\.pm/]) {
    my($name, $inc, $wrong) = @$case;
    my $module = "CPAN::Test::Dummy::Perl5::UseUnsafeINC::$name";
    $app->run_ok("lib", "install", "-L", "inc$inc", "-t", "--dev", $module);
    my $log = $app->dir->child(".state/bead-home/build.log")->slurp;
    like $log, qr/Distribution opts in x_use_unsafe_inc: $inc/, "$name: x_use_unsafe_inc $inc";
    unlike $log, $wrong, "$name: its tests see \@INC as it asked";
    ok defined $version->("inc$inc", $module), "$name: tests pass, and it's installed";
}

# a cpanfile's `dev => 1` takes the developer release for that module only
my $project = cli(clean => 1);
$project->write_cpanfile("requires '$two[0]', dev => 1;\nrequires '$two[1]';\n");
$project->run_ok("install");
my $snap = $project->dir->child("cpanfile.snapshot")->slurp;
like $snap, qr/^  CPAN-Test-Dummy-Perl5-DevRelease-0\.002(?:-TRIAL)?$/m, "dev => 1: the developer release";
like $snap, qr/^  CPAN-Test-Dummy-Perl5-DevRelease2-0\.001$/m, "the other module: the stable one";

done_testing;

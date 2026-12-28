# caravan: per-dist build options in the cpanfile, configure_args and env (PER-73)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli();
my $dir = $app->dir;

# Caravan::Test::Opts records what its Makefile.PL saw: @ARGV and $ENV{CARAVAN_TEST_OPT}
my $root = $dir->child('build/Caravan-Test-Opts-1');
$root->child('lib/Caravan/Test')->mkpath;
$root->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
my @seen = grep { /^SEEN=/ } @ARGV;
open my $fh, ">", "lib/Caravan/Test/Opts.pm" or die;
printf $fh qq{package Caravan::Test::Opts;\nour \$VERSION = "1";\nour \$ARGS = q{%s};\nour \$ENV = q{%s};\n1;\n}, "@seen", $ENV{CARAVAN_TEST_OPT} || '';
close $fh;
WriteMakefile(NAME => "Caravan::Test::Opts", VERSION => "1");
PL
$root->child('lib/Caravan/Test/Opts.pm')->spew(qq{package Caravan::Test::Opts;\nour \$VERSION = "1";\n1;\n});
$root->child('META.json')->spew(qq({"name":"Caravan-Test-Opts","version":"1","meta-spec":{"version":2},"provides":{"Caravan::Test::Opts":{"file":"lib/Caravan/Test/Opts.pm","version":"1"}}}\n));
$dir->child('vendor')->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('vendor/Caravan-Test-Opts-1.tar.gz'), "Caravan-Test-Opts-1") == 0 or die;

my $seen = sub {
    $app->run_ok("exec", "perl", "-MCaravan::Test::Opts", "-e", 'print "$Caravan::Test::Opts::ARGS|$Caravan::Test::Opts::ENV"');
    $app->stdout;
};

$app->write_cpanfile(<<'CF');
requires 'Caravan::Test::Opts', url => 'vendor/Caravan-Test-Opts-1.tar.gz',
  configure_args => 'SEEN=one',
  env => { CARAVAN_TEST_OPT => 'from-env' };
CF
$app->run_ok("install");
is $seen->(), "SEEN=one|from-env", "configure_args reach Makefile.PL, env its steps";

# other options are another build; the first stays in the artifact repository
$app->write_cpanfile(<<'CF');
requires 'Caravan::Test::Opts', url => 'vendor/Caravan-Test-Opts-1.tar.gz', configure_args => 'SEEN=two';
CF
$app->run_ok("install");
is $seen->(), "SEEN=two|", "changed options: rebuilt";

$app->write_cpanfile(<<'CF');
requires 'Caravan::Test::Opts', url => 'vendor/Caravan-Test-Opts-1.tar.gz';
CF
$app->run_ok("install");
is $seen->(), "|", "no options: a plain build, not one made with options";

$app->write_cpanfile(<<'CF');
requires 'Caravan::Test::Opts', url => 'vendor/Caravan-Test-Opts-1.tar.gz',
  configure_args => 'SEEN=one',
  env => { CARAVAN_TEST_OPT => 'from-env' };
CF
$app->run_ok("install");
unlike $app->stdout, qr/built/, "back to the first options: their build is reused";
is $seen->(), "SEEN=one|from-env";
like $dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Opts-1$/m, "the snapshot names the dist as usual";

# a directory with no META, under a name that isn't the dist's: the cpanfile's url names it
my $checkout = $dir->child('vendor/opts-checkout');
$checkout->child('lib/Caravan/Test')->mkpath;
$checkout->child($_)->spew($root->child($_)->slurp) for 'Makefile.PL', 'lib/Caravan/Test/Opts.pm';
$app->write_cpanfile(<<'CF');
requires 'Caravan::Test::Opts', url => 'vendor/opts-checkout',
  configure_args => 'SEEN=dir',
  env => { CARAVAN_TEST_OPT => 'dir-env' };
CF
$app->run_ok("install");
is $seen->(), "SEEN=dir|dir-env", "a directory's build gets the options too";

done_testing;

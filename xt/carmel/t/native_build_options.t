# bead: per-dist build options in the cpanfile, configure_args and env (PER-73)
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
my $dir = $app->dir;

# Bead::XT::Opts records what its Makefile.PL saw: @ARGV and $ENV{BEAD_XT_OPT}
my $root = $dir->child('build/Bead-XT-Opts-1');
$root->child('lib/Bead/XT')->mkpath;
$root->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
my @seen = grep { /^SEEN=/ } @ARGV;
open my $fh, ">", "lib/Bead/XT/Opts.pm" or die;
printf $fh qq{package Bead::XT::Opts;\nour \$VERSION = "1";\nour \$ARGS = q{%s};\nour \$ENV = q{%s};\n1;\n}, "@seen", $ENV{BEAD_XT_OPT} || '';
close $fh;
WriteMakefile(NAME => "Bead::XT::Opts", VERSION => "1");
PL
$root->child('lib/Bead/XT/Opts.pm')->spew(qq{package Bead::XT::Opts;\nour \$VERSION = "1";\n1;\n});
$root->child('META.json')->spew(qq({"name":"Bead-XT-Opts","version":"1","meta-spec":{"version":2},"provides":{"Bead::XT::Opts":{"file":"lib/Bead/XT/Opts.pm","version":"1"}}}\n));
$dir->child('vendor')->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('vendor/Bead-XT-Opts-1.tar.gz'), "Bead-XT-Opts-1") == 0 or die;

my $seen = sub {
    $app->cmd_ok($bead, "exec", "perl", "-MBead::XT::Opts", "-e", 'print "$Bead::XT::Opts::ARGS|$Bead::XT::Opts::ENV"');
    $app->stdout;
};

$app->write_cpanfile(<<'CF');
requires 'Bead::XT::Opts', url => 'vendor/Bead-XT-Opts-1.tar.gz',
  configure_args => 'SEEN=one',
  env => { BEAD_XT_OPT => 'from-env' };
CF
$app->cmd_ok($bead, "install");
is $seen->(), "SEEN=one|from-env", "configure_args reach Makefile.PL, env its steps";

# other options are another build; the first stays in the artifact repository
$app->write_cpanfile(<<'CF');
requires 'Bead::XT::Opts', url => 'vendor/Bead-XT-Opts-1.tar.gz', configure_args => 'SEEN=two';
CF
$app->cmd_ok($bead, "install");
is $seen->(), "SEEN=two|", "changed options: rebuilt";

$app->write_cpanfile(<<'CF');
requires 'Bead::XT::Opts', url => 'vendor/Bead-XT-Opts-1.tar.gz';
CF
$app->cmd_ok($bead, "install");
is $seen->(), "|", "no options: a plain build, not one made with options";

$app->write_cpanfile(<<'CF');
requires 'Bead::XT::Opts', url => 'vendor/Bead-XT-Opts-1.tar.gz',
  configure_args => 'SEEN=one',
  env => { BEAD_XT_OPT => 'from-env' };
CF
$app->cmd_ok($bead, "install");
unlike $app->stdout, qr/built/, "back to the first options: their build is reused";
is $seen->(), "SEEN=one|from-env";
like $dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-XT-Opts-1$/m, "the snapshot names the dist as usual";

done_testing;

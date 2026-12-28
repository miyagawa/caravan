# caravan: `caravan exec` in a copy of a project uses the copy's own local/, not the local/ of
# the directory the project was installed in (env.json's recorded `base`)
use strict;
use Test::More;
use File::Temp ();
use Capture::Tiny qw(capture);
use File::pushd ();
use Path::Tiny ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();
my $src = File::Temp::tempdir(CLEANUP => 1);
my $dir = "$src/Caravan-Copied-0.01";
system("mkdir", "-p", "$dir/lib/Caravan") == 0 or die;
Path::Tiny->new("$dir/lib/Caravan/Copied.pm")->spew("package Caravan::Copied;\nour \$VERSION = '0.01';\n1;\n");
Path::Tiny->new("$dir/Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan::Copied', VERSION => '0.01');\n");
system("tar", "czf", "$dir.tar.gz", "-C", $src, "Caravan-Copied-0.01") == 0 or die;

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Caravan::Copied', url => 'file://$dir.tar.gz';\n");
$app->run_ok("install", "--local");
ok -e $app->dir->child("local/lib/perl5/Caravan/Copied.pm"), "local/ is rolled out";

# a second checkout: the project's files, its .caravan/ and its local/
my $copy = Path::Tiny->tempdir(CLEANUP => 1);
system("cp", "-R", map($app->dir->child($_)->stringify, qw(cpanfile cpanfile.snapshot .caravan local)), "$copy/") == 0 or die;

my %env = $app->_env;
my ($out, $err, $code) = do {
    local @ENV{keys %env} = values %env;
    my $pushd = File::pushd::pushd("$copy");
    capture { system($caravan, "exec", "perl", "-e", 'print "$ENV{PERL5LIB}\n$ENV{PATH}\n"') };
};
is $code, 0, "caravan exec runs in the copy" or diag $err;
my $orig = $app->dir->realpath;
my $plain = $app->dir;
unlike $out, qr{(?:\Q$orig\E|\Q$plain\E)/local/}, "PERL5LIB and PATH don't name the original project's local/";

done_testing;

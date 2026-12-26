# bead: `bead test-deps` runs each suite with site_perl off @INC (Bead::Isolate), as
# `bead exec` does, so a suite loads only what the project resolved and perl's core
# library. The shell's PERL5OPT is not passed on.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);
use Path::Tiny ();

my $bead = Bead::Test::bead_bin();

my $mirror = Path::Tiny->tempdir;
my $authors = $mirror->child('authors/id/I/IS/ISO');
$authors->mkpath;

my $tar = Archive::Tar->new;
$tar->add_data("Bead-Test-Isolated-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Isolated", VERSION => "1");\n});
$tar->add_data("Bead-Test-Isolated-1/lib/Bead/Test/Isolated.pm", qq{package Bead::Test::Isolated;\nour \$VERSION = "1";\n1;\n});
$tar->add_data("Bead-Test-Isolated-1/t/inc.t", <<'T');
use strict;
use Config;
use Test::More;
my @site = grep { length } @Config{qw(sitelibexp sitearchexp)};
for my $d (@site) {
    ok !grep({ !ref && $_ eq $d } @INC), "$d is off \@INC";
}
ok $INC{'Bead/Isolate.pm'}, "Bead::Isolate is loaded";
ok !$ENV{BEAD_TEST_SHELL_PERL5OPT_SEEN}, "the shell's PERL5OPT isn't run";
done_testing;
T
$tar->write($authors->child("Bead-Test-Isolated-1.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;

$mirror->child('modules')->mkpath;
my $rows = sprintf "%-40s %s  %s\n", 'Bead::Test::Isolated', 1, 'I/IS/ISO/Bead-Test-Isolated-1.tar.gz';
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n$rows";
gzip \$text => $mirror->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;

my $app = cli(clean => 1);
$app->write_cpanfile("mirror 'file://$mirror';\nrequires 'Bead::Test::Isolated';\n");
$app->cmd_ok($bead, "install");

my $shell = Path::Tiny->tempdir;
$shell->child('BeadTestShellOpt.pm')->spew(qq{package BeadTestShellOpt;\n\$ENV{BEAD_TEST_SHELL_PERL5OPT_SEEN} = 1;\n1;\n});
local $ENV{PERL5OPT} = "-I$shell -MBeadTestShellOpt";
$app->cmd_ok($bead, "test-deps", "Bead::Test::Isolated");
like $app->stdout, qr/Testing Bead-Test-Isolated-1 \.\.\. OK/ or do {
    my($log) = $app->stdout =~ /see (\S+)/;
    diag $app->stdout, $log ? Path::Tiny::path($log)->slurp : '';
};

done_testing;

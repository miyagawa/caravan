# caravan: a dist's INSTALL.SKIP keeps files out of the lib. From cpm's t/42_install_skip.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

# caravan rolls out with ExtUtils::Install (as cpm and Carmel), which applies a dist's
# INSTALL.SKIP: Business-ISBN ships one to keep its README.pod out of the lib
my $app = cli();
$app->dir->child("Skip-Me-0.1/lib/Skip")->mkpath;
$app->write_file("Skip-Me-0.1/Makefile.PL", <<'EOF2');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'Skip::Me', VERSION => '0.1');
EOF2
$app->write_file("Skip-Me-0.1/lib/Skip/Me.pm", "package Skip::Me; 1;\n");
$app->write_file("Skip-Me-0.1/lib/Skip/README.pod", "=head1 NAME\n\nreadme\n\n=cut\n");
$app->write_file("Skip-Me-0.1/INSTALL.SKIP", "# comment\n\nREADME\\.pod\n");

my $lib = $app->dir->child("lib");
$app->run("lib", "install", "-L", "lib", "./Skip-Me-0.1");
is $app->exit_code, 0 or diag $app->stderr;
ok -f "$lib/lib/perl5/Skip/Me.pm", "Skip/Me.pm installed";
ok !-e "$lib/lib/perl5/Skip/README.pod", "README.pod skipped";

done_testing;

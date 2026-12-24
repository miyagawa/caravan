use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;

use Bead::XT::Cpm;
use Path::Tiny;
use File::pushd 'tempd';

# bead never runs `make install`, so it applies a dist's INSTALL.SKIP itself, as
# ExtUtils::Install does: Business-ISBN ships one to keep its README.pod out of the lib
my $guard = tempd;
my $dist = Path::Tiny->new("Skip-Me-0.1");
$dist->child("lib/Skip")->mkpath;
chdir $dist;
Path::Tiny->new("Makefile.PL")->spew(<<'EOF2');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'Skip::Me', VERSION => '0.1');
EOF2
Path::Tiny->new("lib/Skip/Me.pm")->spew("package Skip::Me; 1;\n");
Path::Tiny->new("lib/Skip/README.pod")->spew("=head1 NAME\n\nreadme\n\n=cut\n");
Path::Tiny->new("INSTALL.SKIP")->spew("# comment\n\nREADME\\.pod\n");

chdir "..";
my $r = cpm_install "./Skip-Me-0.1";
is $r->exit, 0 or diag $r->err;
ok -f $r->local . "/lib/perl5/Skip/Me.pm", "Skip/Me.pm installed";
ok !-e $r->local . "/lib/perl5/Skip/README.pod", "README.pod skipped";

done_testing;
